#![forbid(unsafe_code)]

//! How the last start ended, and how many came in a row, over the probe
//! `esp32s31-last-boot`: each way a program ends is made on the board, and the next
//! start says what it reads. One case, since each step stands on the count the one
//! before it left; every step is measured before any is judged. Another cuts the power again
//! and again: each start has to answer. See the README.

mod baseband;
mod console;
mod gates;
mod harts;
mod psram;

use std::time::{Duration, Instant};

use oer_hil_host_harness::{Case, CrashChain, Cx, Failure, Scenario};
use oer_hil_services_last_boot::{
    AskBrownout, AskStart, Brownout, CAUSES, Detector, End, FAULT, LOAD_ANSWERED, REFUSED, Request,
    SayWell, Started, Way, Window, is_the_load,
};
use oer_portable_machine_riscv::TrapCause;
use oer_protocols_hil_protocol::{
    self as evidence, BootEvidence, GetBootStatus, ResetReason, Stood,
};
use oer_protocols_host_link_wire::Service as _;

const SCENARIO: Scenario = Scenario::new("last-boot", "esp32s31-last-boot", &[Request::KEYS]);

/// The bound of an answer: none does more than a store.
const ANSWER: Duration = Duration::from_secs(5);
/// How long after the order a program that nothing feeds the watchdog of is gone, by the loss
/// of its console or the next start's first word: the hold is 9 s from the last feed, which
/// came up to a second before the order, and a start takes less than a second and a half.
const STARVED: core::ops::RangeInclusive<Duration> =
    Duration::from_millis(7_900)..=Duration::from_millis(10_500);

/// The most that an end takes which the program asks for itself, the whole chip's reset too:
/// the watchdog of a start that did not find the request gives the same cause nine seconds
/// later.
const AT_ONCE: Duration = Duration::from_secs(2);
/// How long the console is left alone from the order on: the end by the watchdog, and the whole
/// of the start after it.
const UNREAD: Duration = Duration::from_secs(16);
/// The most from the bootstrap's first step to the program, read or not: its own deadline.
const TO_THE_PROGRAM: Duration = Duration::from_secs(2);
/// The least of it where nobody reads: a start that is read takes less than a tenth of a second.
const UNREAD_AT_LEAST: Duration = Duration::from_millis(200);

/// How far behind a refused load the hart is told of it, in octets of code: some tens were seen.
const TOLD_WITHIN: u32 = 0x100;

/// The bound of an end: longer than any hold of the watchdog.
const GONE: Duration = Duration::from_secs(20);

const CASES: &[Case] = &[
    Case {
        name: "each-end-is-told",
        within: Duration::from_secs(180),
        run,
    },
    Case {
        name: "each-cut-is-answered",
        within: Duration::from_secs(180),
        run: cuts,
    },
    Case {
        name: "the-console-comes-back",
        within: Duration::from_secs(180),
        run: console::comes_back,
    },
    Case {
        name: "a-start-is-heard-before-its-console-is-on",
        within: Duration::from_secs(180),
        run: console::is_heard_before_it_is_on,
    },
    Case {
        name: "a-failure-at-the-first-line-is-told",
        within: Duration::from_secs(180),
        run: console::tells_the_first_line,
    },
    Case {
        name: "the-supply-is-watched",
        within: Duration::from_secs(180),
        run: watched,
    },
    Case {
        name: "the-gates-are-shut-alone",
        within: Duration::from_secs(180),
        run: gates::are_shut_alone,
    },
    Case {
        name: "the-harts-go-to-the-crystal-and-back",
        within: Duration::from_secs(180),
        run: harts::go_to_the_crystal_and_back,
    },
    Case {
        name: "the-baseband-pll-is-on-behind-every-start",
        within: Duration::from_secs(180),
        run: baseband::is_on_behind_every_start,
    },
    Case {
        name: "measure-the-psram-goes-to-half-sleep-and-back",
        within: Duration::from_secs(180),
        run: psram::goes_to_half_sleep_and_back,
    },
    Case {
        name: "measure-the-psram-s-supply-goes-off-and-back",
        within: Duration::from_secs(180),
        run: psram::goes_off_and_back,
    },
    Case {
        name: "the-baseband-pll-has-its-own-words",
        within: Duration::from_secs(180),
        run: baseband::has_words_of_the_chip_s_own,
    },
    Case {
        name: "the-baseband-pll-goes-off-and-back",
        within: Duration::from_secs(180),
        run: baseband::goes_off_and_comes_back,
    },
    Case {
        name: "a-stack-s-guard-speaks",
        within: Duration::from_secs(180),
        run: a_stack_s_guard_speaks,
    },
];

/// The cuts of the board's power, one after the other. Whether the host's search for the board
/// falls on the program's first words is a matter of milliseconds: where that lost them, it
/// was in seven starts of twelve.
const CUTS: usize = 12;

fn main() -> oer_hil_host_harness::Main {
    oer_hil_host_harness::main(&SCENARIO, &[oer_hil_host_harness::Group::any(CASES)])
}

/// What a start says of a detector that it did not find as the bootstrap writes it.
///
/// SOURCE: `soc/espressif/esp32s31/composition/src/start.rs`, `ground`.
const SET_UP_ANEW: &str = "the brownout detector stood otherwise, and is set up anew";

/// The program finds the brownout detector as the bootstrap left it, so its start says nothing of
/// it; it switches the detector off and on again, and each time the words are what was written.
fn watched(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let before = cx.heard()?.len();
    cx.call(End(Way::Restart), ANSWER)?;
    cx.leaves_its_boot(ANSWER)?;
    cx.follow_restart()?;
    let told = cx.call(AskBrownout, ANSWER)?;
    cx.measure("brownout", serde_json::to_value(told).unwrap_or_default());
    let anew = console::said_since(cx, before)?.any(|said| said.format == SET_UP_ANEW);
    if anew {
        return Err(Failure::Fail(SET_UP_ANEW.into()));
    }
    let wanted = Brownout {
        started: Detector::On,
        off: Detector::Off,
        on: Detector::On,
    };
    if told == wanted {
        Ok(())
    } else {
        Err(Failure::Fail(format!("the detector was {told:?}")))
    }
}

/// The next start answers within it where the guard ended the program: before the watchdog would.
const GUARDED: Duration = Duration::from_secs(5);

/// What a hart reads as the cause of its reset: a power-on, the software's reset of the
/// harts' system, the RTC watchdog's of the same, and the RTC watchdog's of its whole
/// domain, the whole chip.
const POWER_ON: u8 = 0x01;
const SOFTWARE: u8 = 0x03;
const WATCHDOG_OF_THE_SYSTEM: u8 = 0x09;
const WATCHDOG_OF_ALL: u8 = 0x10;
/// The host's, by the USB console's RTS.
const HOST: u8 = 0x17;

/// A step: what is done to the running program, and what the next start is told.
struct Step {
    name: &'static str,
    act: Act,
    /// The reason the protocol gives, and the chip's own code.
    cause: (ResetReason, u8),
    /// Where hart 0 stood.
    stood: Place,
    end: Told,
    starts: u32,
}

/// Where the hart of the program is told to have stood, by what tells it from the others.
/// The image has no hart 1, so that one is told to have been held, whatever the ROM found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Place {
    /// The reset took the counter too: the supply's, or that of the RTC's domain.
    Untold,
    /// At an address.
    Somewhere,
    /// On the refused load inside the handler of the illegal instruction.
    Locked,
    Another,
}

impl Place {
    fn of(told: &BootEvidence) -> Self {
        let [hart0, Stood::Held] = told.stood else {
            return Self::Another;
        };
        match hart0 {
            Stood::Untold => Self::Untold,
            Stood::At(_) => Self::Somewhere,
            Stood::Locked { first, later } => {
                // The first exception has its own record too, by the program's handler.
                let recorded = match &told.end {
                    evidence::End::Exception(fault) => Some(fault.trap.mepc),
                    _ => None,
                };
                if TrapCause::of(first.cause) == TrapCause::IllegalInstruction
                    && recorded == Some(first.mepc)
                    && TrapCause::of(later.cause) == TrapCause::LoadAccessFault
                    && is_the_load(later.mtval)
                    && later.mepc != first.mepc
                {
                    Self::Locked
                } else {
                    Self::Another
                }
            }
            Stood::Held => Self::Another,
        }
    }
}

#[derive(Clone, Copy)]
enum Act {
    /// The hub's port goes off and on.
    PowerCycle,
    /// The host resets the board.
    Reset,
    /// The program ends so.
    End(Way),
    /// It says it is well first.
    WellThen(Way),
    /// The program ends so, with nobody at its console.
    Unread(Way),
}

/// The end that is told, by what tells it from the others.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Told {
    Unrecorded,
    Refused(&'static str),
    /// An exception on an instruction that is none, with what was read after it.
    IllegalInstruction,
    /// The same, whose path failed before that reading was whole: its registers alone.
    IllegalInstructionAlone,
    /// The first on an interrupt stack.
    IllegalInstructionInAnInterrupt,
    /// An access fault of the load from an unmapped page, by its address.
    RefusedLoad,
    /// The same, told behind the load: the load's own instruction is told, and lies before `mepc`.
    RefusedLoadToldLate,
    Program(&'static str),
    Restart,
    Another,
}

impl Told {
    fn of(end: &evidence::End) -> Self {
        match end {
            evidence::End::Unrecorded => Self::Unrecorded,
            evidence::End::Refused { reason } if reason.as_str() == REFUSED => {
                Self::Refused(REFUSED)
            }
            evidence::End::Exception(fault)
                if TrapCause::of(fault.trap.mcause) == TrapCause::IllegalInstruction
                    && fault.observed.is_some() =>
            {
                // On an interrupt's stack `mscratch` keeps the task's `sp`, and else they are
                // one: the entry swaps them, and the exception was entered from there.
                if fault.trap.sp != fault.trap.mscratch {
                    Self::IllegalInstructionInAnInterrupt
                } else {
                    Self::IllegalInstruction
                }
            }
            evidence::End::Exception(fault)
                if TrapCause::of(fault.trap.mcause) == TrapCause::IllegalInstruction
                    && fault.observed.is_none()
                    && fault.trap.sp == fault.trap.mscratch =>
            {
                Self::IllegalInstructionAlone
            }
            evidence::End::Exception(fault)
                if TrapCause::of(fault.trap.mcause) == TrapCause::LoadAccessFault
                    && is_the_load(fault.trap.mtval) =>
            {
                match fault.trap.failed_access {
                    None => Self::RefusedLoad,
                    Some(made)
                        if (1..=TOLD_WITHIN).contains(&fault.trap.mepc.saturating_sub(made)) =>
                    {
                        Self::RefusedLoadToldLate
                    }
                    Some(_) => Self::Another,
                }
            }
            evidence::End::Program { reason } if reason.as_str() == FAULT => Self::Program(FAULT),
            evidence::End::Program { reason } if reason.as_str() == LOAD_ANSWERED => {
                Self::Program(LOAD_ANSWERED)
            }
            evidence::End::Restart => Self::Restart,
            evidence::End::Refused { .. }
            | evidence::End::Program { .. }
            | evidence::End::Bootstrap { .. }
            | evidence::End::Exception(_)
            | evidence::End::Panic(_)
            | evidence::End::InvalidHart { .. }
            | evidence::End::Fault { .. } => Self::Another,
        }
    }
}

/// The starts that refuse in a row.
const REFUSALS: u16 = 9;
/// What each of them, and the start after them, reads as its reset's cause: the software's, but
/// after the second, the fourth and the eighth, whose failure resets the whole chip.
const ROW: [u8; CAUSES] = [
    SOFTWARE,
    SOFTWARE,
    WATCHDOG_OF_ALL,
    SOFTWARE,
    WATCHDOG_OF_ALL,
    SOFTWARE,
    SOFTWARE,
    SOFTWARE,
    WATCHDOG_OF_ALL,
    SOFTWARE,
    0,
    0,
];

const STEPS: &[Step] = &[
    Step {
        name: "power-on",
        act: Act::PowerCycle,
        cause: (ResetReason::PowerOn, POWER_ON),
        stood: Place::Untold,
        end: Told::Unrecorded,
        starts: 1,
    },
    // A hang is reset with the harts' system alone, which keeps where it stood. One in a
    // start whose last start hung is reset with the whole chip, and the next as the first,
    // whatever the program said of itself and however many starts came before.
    Step {
        name: "hang",
        act: Act::End(Way::Starved),
        cause: (ResetReason::RtcWatchdog, WATCHDOG_OF_THE_SYSTEM),
        stood: Place::Somewhere,
        end: Told::Unrecorded,
        starts: 2,
    },
    Step {
        name: "hang-again",
        act: Act::End(Way::Starved),
        cause: (ResetReason::RtcWatchdog, WATCHDOG_OF_ALL),
        stood: Place::Untold,
        end: Told::Unrecorded,
        starts: 3,
    },
    Step {
        name: "hang-a-third-time",
        act: Act::End(Way::Starved),
        cause: (ResetReason::RtcWatchdog, WATCHDOG_OF_THE_SYSTEM),
        stood: Place::Somewhere,
        end: Told::Unrecorded,
        starts: 4,
    },
    Step {
        name: "well-then-hang",
        act: Act::WellThen(Way::Starved),
        cause: (ResetReason::RtcWatchdog, WATCHDOG_OF_ALL),
        stood: Place::Untold,
        end: Told::Unrecorded,
        starts: 1,
    },
    Step {
        name: "host-reset",
        act: Act::Reset,
        cause: (ResetReason::UsbSerialJtag, HOST),
        stood: Place::Somewhere,
        end: Told::Unrecorded,
        starts: 2,
    },
    Step {
        name: "hang-after-it",
        act: Act::End(Way::Starved),
        cause: (ResetReason::RtcWatchdog, WATCHDOG_OF_THE_SYSTEM),
        stood: Place::Somewhere,
        end: Told::Unrecorded,
        starts: 3,
    },
    // The program restarts, the next start refuses, and the one after it answers.
    Step {
        name: "refused-start",
        act: Act::End(Way::RefusedStarts(1)),
        cause: (ResetReason::Software, SOFTWARE),
        stood: Place::Somewhere,
        end: Told::Refused(REFUSED),
        starts: 2,
    },
    // A failure that is recorded, in the second start of a row whose first failed so: the
    // whole chip is reset, and at once. The record tells the end as ever.
    Step {
        name: "trap-after-the-refusal",
        act: Act::End(Way::Trapped),
        cause: (ResetReason::RtcWatchdog, WATCHDOG_OF_ALL),
        stood: Place::Untold,
        end: Told::IllegalInstruction,
        starts: 3,
    },
    // That reset left the chip clean, so a hang is told by its place.
    Step {
        name: "hang-after-the-wide-reset",
        act: Act::End(Way::Starved),
        cause: (ResetReason::RtcWatchdog, WATCHDOG_OF_THE_SYSTEM),
        stood: Place::Somewhere,
        end: Told::Unrecorded,
        starts: 4,
    },
    // A hang is no recorded failure, so this one is reset as the first. The software's reset
    // leaves what may be what fails: the hang after it has the whole chip reset.
    Step {
        name: "trap-after-a-hang",
        act: Act::End(Way::Trapped),
        cause: (ResetReason::Software, SOFTWARE),
        stood: Place::Somewhere,
        end: Told::IllegalInstruction,
        starts: 5,
    },
    Step {
        name: "hang-after-a-trap",
        act: Act::End(Way::Starved),
        cause: (ResetReason::RtcWatchdog, WATCHDOG_OF_ALL),
        stood: Place::Untold,
        end: Told::Unrecorded,
        starts: 6,
    },
    Step {
        name: "restart",
        act: Act::End(Way::Restart),
        cause: (ResetReason::Software, SOFTWARE),
        stood: Place::Somewhere,
        end: Told::Restart,
        starts: 1,
    },
    Step {
        name: "trap",
        act: Act::End(Way::Trapped),
        cause: (ResetReason::Software, SOFTWARE),
        stood: Place::Somewhere,
        end: Told::IllegalInstruction,
        starts: 2,
    },
    // The second failure of the row, but of a start that had called itself well: it is none of
    // it, and neither is what comes after it.
    Step {
        name: "well-then-trap",
        act: Act::WellThen(Way::Trapped),
        cause: (ResetReason::Software, SOFTWARE),
        stood: Place::Somewhere,
        end: Told::IllegalInstruction,
        starts: 1,
    },
    Step {
        name: "hang-after-a-well-one-s-trap",
        act: Act::End(Way::Starved),
        cause: (ResetReason::RtcWatchdog, WATCHDOG_OF_THE_SYSTEM),
        stood: Place::Somewhere,
        end: Told::Unrecorded,
        starts: 2,
    },
    Step {
        name: "fault",
        act: Act::End(Way::Fault),
        cause: (ResetReason::Software, SOFTWARE),
        stood: Place::Somewhere,
        end: Told::Program(FAULT),
        starts: 3,
    },
    // The second failure behind the other, in the third start of its row: the failures are
    // counted, and not the starts.
    Step {
        name: "fault-again",
        act: Act::End(Way::Fault),
        cause: (ResetReason::RtcWatchdog, WATCHDOG_OF_ALL),
        stood: Place::Untold,
        end: Told::Program(FAULT),
        starts: 4,
    },
    Step {
        name: "well-then-unmapped-flash",
        act: Act::WellThen(Way::Unmapped(Window::Flash)),
        cause: (ResetReason::Software, SOFTWARE),
        stood: Place::Somewhere,
        end: Told::RefusedLoad,
        starts: 1,
    },
    Step {
        name: "unmapped-psram",
        act: Act::End(Way::Unmapped(Window::Psram)),
        cause: (ResetReason::Software, SOFTWARE),
        stood: Place::Somewhere,
        end: Told::RefusedLoad,
        starts: 2,
    },
    Step {
        name: "well-then-no-device",
        act: Act::WellThen(Way::Unmapped(Window::Peripherals)),
        cause: (ResetReason::Software, SOFTWARE),
        stood: Place::Somewhere,
        end: Told::RefusedLoadToldLate,
        starts: 1,
    },
    Step {
        name: "well-then-trap-in-an-interrupt",
        act: Act::WellThen(Way::TrappedInAnInterrupt),
        cause: (ResetReason::Software, SOFTWARE),
        stood: Place::Somewhere,
        end: Told::IllegalInstructionInAnInterrupt,
        starts: 1,
    },
    // The second exception, inside the chip's reading of its interrupt blocks, locks the hart,
    // which stands until the watchdog. The first one's record is whole and has nothing of that
    // reading, and the chip keeps both.
    Step {
        name: "trap-in-the-handler",
        act: Act::End(Way::TrappedTwice),
        cause: (ResetReason::RtcWatchdog, WATCHDOG_OF_THE_SYSTEM),
        stood: Place::Locked,
        end: Told::IllegalInstructionAlone,
        starts: 2,
    },
    // The chip keeps them still, and the hart stood elsewhere.
    Step {
        name: "well-then-fault-after-the-lock-up",
        act: Act::WellThen(Way::Fault),
        cause: (ResetReason::Software, SOFTWARE),
        stood: Place::Somewhere,
        end: Told::Program(FAULT),
        starts: 1,
    },
    // Nobody reads the console from the order until the next start has long run: each line of
    // that start waits for a reader, and it comes to its program all the same.
    Step {
        name: "hang-unread",
        act: Act::Unread(Way::Starved),
        cause: (ResetReason::RtcWatchdog, WATCHDOG_OF_THE_SYSTEM),
        stood: Place::Somewhere,
        end: Told::Unrecorded,
        starts: 2,
    },
    // So many starts refuse one after the other, each a recorded failure of the row.
    Step {
        name: "refused-starts",
        act: Act::End(Way::RefusedStarts(REFUSALS)),
        cause: (ResetReason::Software, SOFTWARE),
        stood: Place::Somewhere,
        end: Told::Refused(REFUSED),
        starts: REFUSALS as u32 + 1,
    },
];

impl Step {
    /// What of `told` is not as the step expects; none where all of it is.
    fn differs(&self, told: &BootEvidence) -> Option<String> {
        let end = Told::of(&told.end);
        let cause = (told.reset_reason, told.raw_reset_reason);
        let stood = Place::of(told);
        (cause != self.cause
            || stood != self.stood
            || end != self.end
            || told.starts != self.starts)
            .then(|| {
                format!(
                    "{}: expected {:?}, {:?}, {:?} and {} starts; read {:?}, {:x?}, {:?} and {}",
                    self.name,
                    self.cause,
                    self.stood,
                    self.end,
                    self.starts,
                    cause,
                    told.stood,
                    told.end,
                    told.starts
                )
            })
    }
}

impl Step {
    /// What of the `chain` of calls is not as the step expects: an exception inside an interrupt
    /// has a whole one, and no other end has any.
    fn unlike(&self, chain: Option<&CrashChain>) -> Option<String> {
        let expected = self.end == Told::IllegalInstructionInAnInterrupt;
        (chain.is_some() != expected || chain.is_some_and(|chain| !chain.whole))
            .then(|| format!("{}: the chain of calls is {chain:?}", self.name))
    }
}

/// Why a program ended by `way` was gone too early or too late, `after` the order; none where it
/// was neither.
fn untimely(way: Way, after: Duration) -> Option<String> {
    let expected = match way {
        // Nothing but the watchdog ends these.
        Way::Starved | Way::TrappedTwice => STARVED,
        Way::RefusedStarts(_)
        | Way::Trapped
        | Way::OverStack
        | Way::TrappedInAnInterrupt
        | Way::Fault
        | Way::PsramHalfSleep
        | Way::PsramCut
        | Way::Restart
        | Way::RestartWithoutConsole
        | Way::AtTheFirstLine(_)
        | Way::Unmapped(_) => Duration::ZERO..=AT_ONCE,
    };
    (!expected.contains(&after))
        .then(|| format!("ended after {after:?}, expected within {expected:?}"))
}

/// Why the program of a start after `act` began too early or too late; none where neither.
fn began_untimely(act: Act, started: &Started) -> Option<String> {
    let after = Duration::from_micros(started.after_micros.into());
    let expected = match act {
        Act::Unread(_) => UNREAD_AT_LEAST..=TO_THE_PROGRAM,
        Act::PowerCycle | Act::Reset | Act::End(_) | Act::WellThen(_) => {
            Duration::ZERO..=TO_THE_PROGRAM
        }
    };
    (!expected.contains(&after)).then(|| {
        format!("the program began {after:?} after the bootstrap, expected within {expected:?}")
    })
}

/// Why `told` is no hit of the guard below the task's stack; none where it is one: a breakpoint, by the
/// hart's trigger, in a task, whose `sp` is `mscratch` too, and the software's reset.
fn unlike_a_guard(told: &BootEvidence) -> Option<String> {
    let lawful = matches!(
        &told.end,
        evidence::End::Exception(fault)
            if TrapCause::of(fault.trap.mcause) == TrapCause::Breakpoint
                && fault.trap.sp == fault.trap.mscratch
                && fault.observed.is_some()
    ) && (told.reset_reason, told.raw_reset_reason)
        == (ResetReason::Software, SOFTWARE);
    (!lawful).then(|| {
        format!(
            "expected a breakpoint in a task and the software's reset; read {:#04x} and {:x?}",
            told.raw_reset_reason, told.end
        )
    })
}

/// A task goes down its stack by calls: the store that comes to the guard below it ends the
/// program, and the next start is told where.
fn a_stack_s_guard_speaks(cx: &mut Cx<'_>) -> Result<(), Failure> {
    cx.reset()?;
    cx.call(End(Way::OverStack), ANSWER)?;
    let ordered = Instant::now();
    cx.leaves_its_boot(GONE)?;
    cx.follow_restart()?;
    let after = ordered.elapsed();
    let told = cx.call(GetBootStatus, ANSWER)?;
    cx.measure(
        "told",
        serde_json::json!({
            "cause": told.raw_reset_reason,
            "end": format!("{:x?}", told.end),
            "after_ms": after.as_millis(),
        }),
    );
    if let Some(unlike) = unlike_a_guard(&told) {
        return Err(Failure::Fail(unlike));
    }
    if after > GUARDED {
        return Err(Failure::Fail(format!(
            "the next start answered after {after:?}"
        )));
    }
    Ok(())
}

/// Each start after a cut of the power says its Hello.
fn cuts(cx: &mut Cx<'_>) -> Result<(), Failure> {
    for _ in 0..CUTS {
        cx.power_cycle()?;
    }
    Ok(())
}

fn run(cx: &mut Cx<'_>) -> Result<(), Failure> {
    let mut differ = Vec::new();
    for step in STEPS {
        let gone = match step.act {
            Act::PowerCycle => {
                cx.power_cycle()?;
                None
            }
            Act::Reset => {
                cx.reset()?;
                None
            }
            Act::End(way) => Some((way, end(cx, way)?)),
            Act::WellThen(way) => {
                cx.call(SayWell, ANSWER)?;
                Some((way, end(cx, way)?))
            }
            Act::Unread(way) => {
                cx.call(End(way), ANSWER)?;
                cx.follow_restart_unread(UNREAD)?;
                None
            }
        };
        let told = cx.call(GetBootStatus, ANSWER)?;
        let started = cx.call(AskStart, ANSWER)?;
        cx.measure(
            step.name,
            serde_json::json!({
                "cause": told.raw_reset_reason,
                "stood": format!("{:x?}", told.stood),
                "end": format!("{:?}", told.end),
                "starts": told.starts,
                "gone_ms": gone.map(|(_, after)| after.as_millis()),
                "began_ms": started.after_micros / 1_000,
            }),
        );
        let untimely = gone.and_then(|(way, after)| untimely(way, after));
        for why in [untimely, began_untimely(step.act, &started)]
            .into_iter()
            .flatten()
        {
            differ.push(format!("{}: {why}", step.name));
        }
        if let Act::End(Way::RefusedStarts(REFUSALS)) = step.act {
            cx.measure("row", serde_json::json!(started.causes));
            if started.causes != ROW {
                differ.push(format!(
                    "{}: expected the causes {ROW:x?}, read {:x?}",
                    step.name, started.causes
                ));
            }
        }
        differ.extend(step.differs(&told));
        let chain = cx.crash_chain(ANSWER)?;
        if let Some(chain) = &chain {
            cx.measure(
                format!("{}-chain", step.name),
                serde_json::json!(chain.lines),
            );
        }
        differ.extend(step.unlike(chain.as_ref()));
    }
    if differ.is_empty() {
        Ok(())
    } else {
        Err(Failure::Fail(differ.join("; ")))
    }
}

/// Have the program end in `way`, and go on with the start that answers next: how long after
/// the order it was gone.
fn end(cx: &mut Cx<'_>, way: Way) -> Result<Duration, Failure> {
    cx.call(End(way), ANSWER)?;
    let gone = cx.leaves_its_boot(GONE)?;
    cx.follow_restart()?;
    Ok(gone)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_hil_services_last_boot::LOADED_AT;

    /// `mcause` of an illegal instruction, of a load access fault and of a breakpoint.
    const ILLEGAL_INSTRUCTION: u32 = 2;
    const LOAD_ACCESS_FAULT: u32 = 5;
    const BREAKPOINT: u32 = 3;
    use evidence::LockupException;

    fn told(cause: (ResetReason, u8), end: evidence::End, starts: u32) -> BootEvidence {
        stands([Stood::At(0x2f00_31b2), Stood::Held], cause, end, starts)
    }

    fn stands(
        stood: [Stood; 2],
        cause: (ResetReason, u8),
        end: evidence::End,
        starts: u32,
    ) -> BootEvidence {
        BootEvidence {
            stood,
            reset_reason: cause.0,
            raw_reset_reason: cause.1,
            raw_reset_reason_hart1: 0,
            end,
            starts,
        }
    }

    /// A hit of the guard is told by its cause and the task's stack; an exception of the same cause on an
    /// interrupt's stack, and one of another cause, is none.
    #[test]
    fn a_guard_s_hit_is_a_breakpoint_in_a_task() {
        let told = |mcause, sp, cause| BootEvidence {
            reset_reason: ResetReason::Software,
            raw_reset_reason: cause,
            raw_reset_reason_hart1: cause,
            stood: [Stood::Untold; 2],
            end: evidence::End::Exception(evidence::ExceptionFault {
                trap: evidence::TrapState {
                    hart: 0,
                    mcause,
                    mepc: 0,
                    mtval: 0,
                    ra: 0,
                    sp,
                    mscratch: 0x100,
                    failed_access: None,
                },
                observed: Some(evidence::TrapObservation {
                    stop_confirmed: false,
                    mtvec: 0,
                    mtvt: 0,
                    pending: [0; evidence::TRAP_SOURCE_WORDS],
                }),
            }),
            starts: 1,
        };
        assert_eq!(unlike_a_guard(&told(BREAKPOINT, 0x100, SOFTWARE)), None);
        for other in [
            told(ILLEGAL_INSTRUCTION, 0x100, SOFTWARE),
            told(BREAKPOINT, 0x80, SOFTWARE),
            told(BREAKPOINT, 0x100, 0x09),
        ] {
            assert!(unlike_a_guard(&other).is_some(), "{other:?} passes");
        }
    }

    /// The whole chip's reset that a program asks for and the one of a watchdog that nobody fed
    /// have one cause: the time tells them apart.
    #[test]
    fn an_end_is_timely_by_what_makes_it() {
        let nine = Duration::from_millis(9_200);
        for (way, after, timely) in [
            (Way::Trapped, Duration::from_millis(400), true),
            (Way::Trapped, nine, false),
            (Way::RefusedStarts(1), nine, false),
            (Way::Starved, nine, true),
            (Way::TrappedTwice, nine, true),
            (Way::TrappedTwice, Duration::from_millis(400), false),
        ] {
            assert_eq!(untimely(way, after).is_none(), timely, "{way:?} {after:?}");
        }
        let (read, unread) = (Act::End(Way::Starved), Act::Unread(Way::Starved));
        for (act, after_micros, timely) in [
            (read, 70_000, true),
            (unread, 420_000, true),
            // Somebody read the console.
            (unread, 70_000, false),
            (unread, 2_300_000, false),
            (read, 2_300_000, false),
        ] {
            let started = Started {
                after_micros,
                causes: [0; CAUSES],
            };
            assert_eq!(began_untimely(act, &started).is_none(), timely);
        }
    }

    /// The whole chip is reset after the starts of the row that double.
    #[test]
    fn the_row_is_as_the_rule_has_it() {
        let wide = (0..)
            .zip(ROW)
            .filter(|(_, cause)| *cause == WATCHDOG_OF_ALL)
            .map(|(after, _)| after)
            .collect::<Vec<u32>>();
        assert_eq!(wide, [2, 4, 8]);
        let read = ROW.iter().filter(|cause| **cause != 0).count();
        assert_eq!(read, REFUSALS as usize + 1);
    }

    /// A lock-up passes with its two exceptions in their order alone, and is told of no
    /// other end.
    #[test]
    fn a_lock_up_is_the_illegal_instruction_and_then_the_load() {
        const FIRST: LockupException = LockupException {
            cause: ILLEGAL_INSTRUCTION,
            mtval: 0,
            mepc: 0x2f00_31b2,
        };
        const LATER: LockupException = LockupException {
            cause: LOAD_ACCESS_FAULT,
            mtval: 0x53ff_f000 | LOADED_AT,
            mepc: 0x2f00_2880,
        };
        let recorded = || {
            evidence::End::Exception(evidence::ExceptionFault {
                trap: evidence::TrapState {
                    hart: 0,
                    mcause: ILLEGAL_INSTRUCTION,
                    mepc: FIRST.mepc,
                    mtval: 0,
                    ra: 0,
                    sp: 0,
                    mscratch: 0,
                    failed_access: None,
                },
                observed: None,
            })
        };
        let of = |stood, end| {
            Place::of(&stands(
                stood,
                (ResetReason::RtcWatchdog, WATCHDOG_OF_THE_SYSTEM),
                end,
                1,
            ))
        };
        let locked = |first, later| [Stood::Locked { first, later }, Stood::Held];
        assert_eq!(of(locked(FIRST, LATER), recorded()), Place::Locked);
        for other in [
            of(locked(LATER, FIRST), recorded()),
            // Of another exception than the program's own record.
            of(locked(FIRST, LATER), evidence::End::Restart),
            of(locked(FIRST, FIRST), recorded()),
            // A hart that this image has not.
            of([Stood::At(4), Stood::At(4)], evidence::End::Restart),
        ] {
            assert_eq!(other, Place::Another);
        }
        assert_eq!(
            of([Stood::At(4), Stood::Held], recorded()),
            Place::Somewhere
        );
        assert_eq!(of([Stood::Untold, Stood::Held], recorded()), Place::Untold);
    }

    #[test]
    fn a_step_names_what_differs_and_passes_only_on_all_of_it() {
        let step = STEPS.iter().find(|step| step.name == "hang").unwrap();
        let read = |cause, end, starts| step.differs(&told(cause, end, starts));
        let hung = (ResetReason::RtcWatchdog, WATCHDOG_OF_THE_SYSTEM);
        assert_eq!(read(hung, evidence::End::Unrecorded, 2), None);
        // Everything but where the hart stood, or whether there is a second one.
        for stood in [
            [Stood::Untold, Stood::Held],
            [Stood::At(0x2f00_31b2), Stood::Untold],
        ] {
            let told = stands(stood, hung, evidence::End::Unrecorded, 2);
            assert!(step.differs(&told).is_some(), "{stood:x?} passes");
        }
        for (cause, end, starts) in [
            (
                (ResetReason::Software, SOFTWARE),
                evidence::End::Unrecorded,
                2,
            ),
            // The same watchdog, by its wider reset.
            (
                (ResetReason::RtcWatchdog, WATCHDOG_OF_ALL),
                evidence::End::Unrecorded,
                2,
            ),
            (hung, evidence::End::Restart, 2),
            // The memory did not outlive that reset.
            (hung, evidence::End::Unrecorded, 1),
        ] {
            let differs = read(cause, end, starts).unwrap();
            assert!(differs.starts_with("hang: expected"), "{differs}");
        }
    }

    #[test]
    fn an_end_of_another_reason_is_another() {
        let refused = |reason: &str| evidence::End::Refused {
            reason: reason.try_into().unwrap(),
        };
        assert_eq!(Told::of(&refused(REFUSED)), Told::Refused(REFUSED));
        assert_eq!(Told::of(&refused("console-retire")), Told::Another);
    }

    /// What was read after an illegal instruction tells the path that ended before it was whole.
    #[test]
    fn a_record_without_its_supplement_is_told_apart() {
        let mut fault = evidence::ExceptionFault {
            trap: evidence::TrapState {
                hart: 0,
                mcause: 0x3800_0000 | ILLEGAL_INSTRUCTION,
                mepc: 0,
                mtval: 0,
                ra: 0,
                sp: 0x5400_0000,
                mscratch: 0x5400_0000,
                failed_access: None,
            },
            observed: None,
        };
        let told =
            |fault: &evidence::ExceptionFault| Told::of(&evidence::End::Exception(fault.clone()));
        assert_eq!(told(&fault), Told::IllegalInstructionAlone);
        fault.observed = Some(evidence::TrapObservation {
            stop_confirmed: false,
            mtvec: 0,
            mtvt: 0,
            pending: [0; evidence::TRAP_SOURCE_WORDS],
        });
        assert_eq!(told(&fault), Told::IllegalInstruction);
    }

    /// A load access fault is the one that was asked for only at its address.
    #[test]
    fn a_load_s_fault_at_another_address_is_another() {
        let fault = |mcause, mtval| {
            Told::of(&evidence::End::Exception(evidence::ExceptionFault {
                trap: evidence::TrapState {
                    hart: 0,
                    mcause,
                    mepc: 0,
                    mtval,
                    ra: 0,
                    sp: 0,
                    mscratch: 0,
                    failed_access: None,
                },
                observed: None,
            }))
        };
        let clic = 0x3800_0000;
        let address = 0x53ff_f000 | LOADED_AT;
        assert_eq!(fault(clic | LOAD_ACCESS_FAULT, address), Told::RefusedLoad);
        assert_eq!(fault(clic | LOAD_ACCESS_FAULT, 0), Told::Another);
        assert_eq!(fault(clic | 7, address), Told::Another);
    }

    /// The load's own instruction lies a little before the one at which the hart was told.
    #[test]
    fn a_load_that_was_told_late_is_told_by_its_own_instruction() {
        let told = |failed_access| {
            Told::of(&evidence::End::Exception(evidence::ExceptionFault {
                trap: evidence::TrapState {
                    hart: 0,
                    mcause: 0x3800_0000 | LOAD_ACCESS_FAULT,
                    mepc: 0x5001_79bc,
                    mtval: 0x2700_0000 | LOADED_AT,
                    ra: 0,
                    sp: 0,
                    mscratch: 0,
                    failed_access,
                },
                observed: None,
            }))
        };
        assert_eq!(told(Some(0x5001_79b0)), Told::RefusedLoadToldLate);
        assert_eq!(told(None), Told::RefusedLoad);
        for elsewhere in [0x5001_79bc, 0x5001_79c0, 0x5001_0000] {
            assert_eq!(told(Some(elsewhere)), Told::Another);
        }
    }
}
