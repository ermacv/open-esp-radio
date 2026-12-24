#![forbid(unsafe_code)]

//! How the last start ended, and how many came in a row, over the probe
//! `esp32s31-last-boot`: each way a program ends is made on the board, and the next
//! start says what it reads. One case, since each step stands on the count the one
//! before it left; every step is measured before any is judged. See the README.

use std::time::Duration;

use oer_hil_host_harness::{Case, Cx, Failure, Scenario};
use oer_hil_services_last_boot::{
    End, FAULT, LOAD_ANSWERED, LOADED_AT, REFUSED, Request, SayWell, Way, Window,
};
use oer_protocols_hil_protocol::{
    Service as _,
    base::{self, BootEvidence, GetBootStatus, ResetReason},
};

const SCENARIO: Scenario = Scenario::new("last-boot", "esp32s31-last-boot", &[Request::KEYS]);

/// The bound of an answer: none does more than a store.
const ANSWER: Duration = Duration::from_secs(5);
/// How long after the order a program that nothing feeds the watchdog of is gone, by the loss
/// of its console or the next start's first word: the hold is 9 s from the last feed, which
/// came up to a second before the order, and a start takes less than a second and a half.
const STARVED: core::ops::RangeInclusive<Duration> =
    Duration::from_millis(7_900)..=Duration::from_millis(10_500);

/// The bound of an end: longer than any hold of the watchdog.
const GONE: Duration = Duration::from_secs(20);

const CASES: &[Case] = &[Case {
    name: "each-end-is-told",
    run,
}];

fn main() -> oer_hil_host_harness::Main {
    oer_hil_host_harness::main(&SCENARIO, &[oer_hil_host_harness::Group::any(CASES)])
}

/// `mcause`'s exception code, its lower twelve bits under the CLIC, and the codes of an
/// illegal instruction and of a load access fault (RISC-V Privileged ISA, `mcause`).
const CAUSE: u32 = 0xfff;
const ILLEGAL_INSTRUCTION: u32 = 2;
const LOAD_ACCESS_FAULT: u32 = 5;
/// The bits of an address that [`LOADED_AT`] gives.
const OFFSET: u32 = 0xfff;

/// What a hart reads as the cause of its reset: a power-on, the software's reset of the
/// harts' system, the RTC watchdog's of the same, the RTC watchdog's of its whole domain,
/// and the harts' lock-up.
const POWER_ON: u8 = 0x01;
const SOFTWARE: u8 = 0x03;
const WATCHDOG_OF_THE_SYSTEM: u8 = 0x09;
const WATCHDOG_OF_ALL: u8 = 0x10;
const LOCKUP: u8 = 0x1a;
/// The host's, by the USB console's RTS.
const HOST: u8 = 0x17;

/// A step: what is done to the running program, and what the next start is told.
struct Step {
    name: &'static str,
    act: Act,
    /// The reason the protocol gives, and the chip's own code.
    cause: (ResetReason, u8),
    end: Told,
    starts: u32,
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
}

/// The end that is told, by what tells it from the others.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Told {
    Unrecorded,
    Refused(&'static str),
    /// An exception on an instruction that is none, with what was read after it.
    IllegalInstruction,
    /// The same on an interrupt stack.
    IllegalInstructionInAnInterrupt,
    /// An access fault of the load from an unmapped page, by its address.
    RefusedLoad,
    Program(&'static str),
    Restart,
    Another,
}

impl Told {
    fn of(end: &base::End) -> Self {
        match end {
            base::End::Unrecorded => Self::Unrecorded,
            base::End::Refused { reason } if reason.as_str() == REFUSED => Self::Refused(REFUSED),
            base::End::Exception(fault)
                if fault.trap.mcause & CAUSE == ILLEGAL_INSTRUCTION && fault.observed.is_some() =>
            {
                // On an interrupt's stack `mscratch` keeps the task's `sp`, and else they are
                // one: the entry swaps them, and the exception was entered from there.
                if fault.trap.sp != fault.trap.mscratch {
                    Self::IllegalInstructionInAnInterrupt
                } else {
                    Self::IllegalInstruction
                }
            }
            base::End::Exception(fault)
                if fault.trap.mcause & CAUSE == LOAD_ACCESS_FAULT
                    && fault.trap.mtval & OFFSET == LOADED_AT =>
            {
                Self::RefusedLoad
            }
            base::End::Program { reason } if reason.as_str() == FAULT => Self::Program(FAULT),
            base::End::Program { reason } if reason.as_str() == LOAD_ANSWERED => {
                Self::Program(LOAD_ANSWERED)
            }
            base::End::Restart => Self::Restart,
            base::End::Refused { .. }
            | base::End::Program { .. }
            | base::End::Bootstrap { .. }
            | base::End::Exception(_)
            | base::End::Panic(_)
            | base::End::InvalidHart { .. }
            | base::End::Fault { .. } => Self::Another,
        }
    }
}

const STEPS: &[Step] = &[
    Step {
        name: "power-on",
        act: Act::PowerCycle,
        cause: (ResetReason::PowerOn, POWER_ON),
        end: Told::Unrecorded,
        starts: 1,
    },
    // A hang is reset with the harts' system alone, which keeps where it stood. One in a
    // start whose last start failed is reset with the whole chip, and the next as the first,
    // whatever the program said of itself and however many starts came before.
    Step {
        name: "hang",
        act: Act::End(Way::Starved),
        cause: (ResetReason::RtcWatchdog, WATCHDOG_OF_THE_SYSTEM),
        end: Told::Unrecorded,
        starts: 2,
    },
    Step {
        name: "hang-again",
        act: Act::End(Way::Starved),
        cause: (ResetReason::RtcWatchdog, WATCHDOG_OF_ALL),
        end: Told::Unrecorded,
        starts: 3,
    },
    Step {
        name: "hang-a-third-time",
        act: Act::End(Way::Starved),
        cause: (ResetReason::RtcWatchdog, WATCHDOG_OF_THE_SYSTEM),
        end: Told::Unrecorded,
        starts: 4,
    },
    Step {
        name: "well-then-hang",
        act: Act::WellThen(Way::Starved),
        cause: (ResetReason::RtcWatchdog, WATCHDOG_OF_ALL),
        end: Told::Unrecorded,
        starts: 1,
    },
    Step {
        name: "host-reset",
        act: Act::Reset,
        cause: (ResetReason::UsbSerialJtag, HOST),
        end: Told::Unrecorded,
        starts: 2,
    },
    Step {
        name: "hang-after-it",
        act: Act::End(Way::Starved),
        cause: (ResetReason::RtcWatchdog, WATCHDOG_OF_THE_SYSTEM),
        end: Told::Unrecorded,
        starts: 3,
    },
    // The program restarts, the next start refuses, and the one after it answers.
    Step {
        name: "refused-start",
        act: Act::End(Way::RefusedStart),
        cause: (ResetReason::Software, SOFTWARE),
        end: Told::Refused(REFUSED),
        starts: 2,
    },
    Step {
        name: "trap",
        act: Act::End(Way::Trapped),
        cause: (ResetReason::Software, SOFTWARE),
        end: Told::IllegalInstruction,
        starts: 3,
    },
    // The last start's failure is this one's exception, and no hang.
    Step {
        name: "hang-after-a-trap",
        act: Act::End(Way::Starved),
        cause: (ResetReason::RtcWatchdog, WATCHDOG_OF_ALL),
        end: Told::Unrecorded,
        starts: 4,
    },
    Step {
        name: "fault",
        act: Act::End(Way::Fault),
        cause: (ResetReason::Software, SOFTWARE),
        end: Told::Program(FAULT),
        starts: 5,
    },
    Step {
        name: "restart",
        act: Act::End(Way::Restart),
        cause: (ResetReason::Software, SOFTWARE),
        end: Told::Restart,
        starts: 1,
    },
    Step {
        name: "well-then-fault",
        act: Act::WellThen(Way::Fault),
        cause: (ResetReason::Software, SOFTWARE),
        end: Told::Program(FAULT),
        starts: 1,
    },
    Step {
        name: "unmapped-flash",
        act: Act::End(Way::Unmapped(Window::Flash)),
        cause: (ResetReason::Software, SOFTWARE),
        end: Told::Program(LOAD_ANSWERED),
        starts: 2,
    },
    Step {
        name: "unmapped-psram",
        act: Act::End(Way::Unmapped(Window::Psram)),
        cause: (ResetReason::Software, SOFTWARE),
        end: Told::RefusedLoad,
        starts: 3,
    },
    Step {
        name: "trap-in-an-interrupt",
        act: Act::End(Way::TrappedInAnInterrupt),
        cause: (ResetReason::Software, SOFTWARE),
        end: Told::IllegalInstructionInAnInterrupt,
        starts: 4,
    },
    // The second exception locks the hart, whose own reset ends it; the first one's record
    // is whole.
    Step {
        name: "trap-in-the-handler",
        act: Act::End(Way::TrappedTwice),
        cause: (ResetReason::CpuLockup, LOCKUP),
        end: Told::IllegalInstruction,
        starts: 5,
    },
];

impl Step {
    /// What of `told` is not as the step expects; none where all of it is.
    fn differs(&self, told: &BootEvidence) -> Option<String> {
        let end = Told::of(&told.end);
        let cause = (told.reset_reason, told.raw_reset_reason);
        (cause != self.cause || end != self.end || told.starts != self.starts).then(|| {
            format!(
                "{}: expected {:?}, {:?} and {} starts; read {:?}, {:?} and {}",
                self.name, self.cause, self.end, self.starts, cause, told.end, told.starts
            )
        })
    }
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
        };
        let told = cx.call(GetBootStatus, ANSWER)?;
        cx.measure(
            step.name,
            serde_json::json!({
                "cause": told.raw_reset_reason,
                "end": format!("{:?}", told.end),
                "starts": told.starts,
                "gone_ms": gone.map(|(_, after)| after.as_millis()),
            }),
        );
        if let Some((Way::Starved, after)) = gone
            && !STARVED.contains(&after)
        {
            differ.push(format!(
                "{}: the watchdog ended it after {after:?}, expected within {STARVED:?}",
                step.name
            ));
        }
        differ.extend(step.differs(&told));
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

    fn told(cause: (ResetReason, u8), end: base::End, starts: u32) -> BootEvidence {
        BootEvidence {
            reset_reason: cause.0,
            raw_reset_reason: cause.1,
            raw_reset_reason_hart1: 0,
            end,
            starts,
        }
    }

    #[test]
    fn a_step_names_what_differs_and_passes_only_on_all_three() {
        let step = STEPS.iter().find(|step| step.name == "hang").unwrap();
        let read = |cause, end, starts| step.differs(&told(cause, end, starts));
        let hung = (ResetReason::RtcWatchdog, WATCHDOG_OF_THE_SYSTEM);
        assert_eq!(read(hung, base::End::Unrecorded, 2), None);
        for (cause, end, starts) in [
            ((ResetReason::Software, SOFTWARE), base::End::Unrecorded, 2),
            // The same watchdog, by its wider reset.
            (
                (ResetReason::RtcWatchdog, WATCHDOG_OF_ALL),
                base::End::Unrecorded,
                2,
            ),
            (hung, base::End::Restart, 2),
            // The memory did not outlive that reset.
            (hung, base::End::Unrecorded, 1),
        ] {
            let differs = read(cause, end, starts).unwrap();
            assert!(differs.starts_with("hang: expected"), "{differs}");
        }
    }

    #[test]
    fn an_end_of_another_reason_is_another() {
        let refused = |reason: &str| base::End::Refused {
            reason: reason.try_into().unwrap(),
        };
        assert_eq!(Told::of(&refused(REFUSED)), Told::Refused(REFUSED));
        assert_eq!(Told::of(&refused("console-retire")), Told::Another);
    }

    /// A load access fault is the one that was asked for only at its address.
    #[test]
    fn a_load_s_fault_at_another_address_is_another() {
        let fault = |mcause, mtval| {
            Told::of(&base::End::Exception(base::ExceptionFault {
                trap: base::TrapState {
                    hart: 0,
                    mcause,
                    mepc: 0,
                    mtval,
                    ra: 0,
                    sp: 0,
                    mscratch: 0,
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
}
