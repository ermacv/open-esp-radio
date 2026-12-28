//! The HIL console over the chip's USB console on the
//! ESP32-S31: the one mount of probes and of images on `oer` alike.

pub mod profile;

pub use oer_soc_espressif_esp32s31_composition::host_link::{
    Image, Mount, SaysWell, boot_identity,
};

use oer_protocols_hil_agent::evidence::{Beside, Boot, Observers};
use oer_protocols_hil_protocol::{
    BootEvidence, CrashStack, End, ExceptionFault, FoundAddress, GetBootStatus, GetCrashStack,
    GetStackDepths, GetUnservedLines, HartStacks, LockupException, PlatformPanic, RefusedStep,
    ResetReason, StackDepths, Stood, TrapObservation, TrapState, UnservedLines,
};
use oer_protocols_host_link_device::{
    lanes::LogLanes,
    serve::{Run, Serve},
};
use oer_soc_espressif_esp32s31_composition::{
    console::Console,
    exception, host_link, platform,
    reset_causes::{HpcoreResetCause, ResetCause},
    start::{self, Last, PreviousException, Trapped},
    stood,
};
use oer_soc_espressif_family_platform_runtime::{crash_stack, stacks};

/// Serve the host over `console` (the chip's, or a probe's own of its type) until the chip
/// resets, as [`host_link::serve`] does, and besides it how the `last` start ended.
pub async fn serve<R, O, D>(
    console: &mut Console<'_>,
    boot: u64,
    last: &Last,
    image: Image,
    mount: Mount<'_, O, D, impl LogLanes>,
) -> !
where
    R: Serve<O>,
    R::Command: Run<D>,
{
    let Mount {
        writer,
        observer,
        commander,
        lanes,
    } = mount;
    host_link::serve::<Beside<R>, _, D>(
        console,
        boot,
        image,
        Mount {
            writer,
            observer: &mut Observers {
                boot: Observed { last },
                own: observer,
            },
            commander,
            lanes,
        },
    )
    .await
}

/// What this boot observed, as the image read it.
struct Observed<'a> {
    last: &'a Last,
}

impl Boot for Observed<'_> {
    fn boot_status(&mut self, GetBootStatus: GetBootStatus) -> BootEvidence {
        let cause = self.last.cause();
        BootEvidence {
            reset_reason: reset_reason(cause),
            raw_reset_reason: cause.code().to_u8(),
            raw_reset_reason_hart1: self.last.cause_of_hart1().code().to_u8(),
            stood: self.last.stood.map(told),
            end: end(&self.last.end),
            starts: self.last.starts,
        }
    }

    fn stack_depths(&mut self, GetStackDepths: GetStackDepths) -> StackDepths {
        let octets = |depth: stacks::Depth| u32::try_from(depth.octets()).unwrap_or(u32::MAX);
        StackDepths {
            harts: stacks::depths().map(|hart| HartStacks {
                task: octets(hart.task),
                interrupt: octets(hart.interrupt),
            }),
        }
    }

    fn unserved_lines(&mut self, GetUnservedLines: GetUnservedLines) -> UnservedLines {
        UnservedLines {
            harts: platform::unserved_lines(),
        }
    }

    fn crash_stack(&mut self, GetCrashStack: GetCrashStack) -> CrashStack {
        let mut told = CrashStack::default();
        crash_stack::last(|found| {
            // The chip keeps no more than the protocol takes, which is checked as the program is built.
            let _taken = told.found.push(FoundAddress {
                words: found.words,
                address: found.address,
            });
        });
        told
    }
}

const _: () = const {
    if crash_stack::ADDRESSES > oer_protocols_hil_protocol::CRASH_ADDRESSES {
        panic!("the protocol takes every address that the chip keeps of a stack");
    }
};

/// Where a hart stood, as the evidence says it.
fn told(stood: stood::Stood) -> Stood {
    let exception = |one: stood::Exception| LockupException {
        cause: one.cause,
        mtval: one.value,
        mepc: one.address,
    };
    match stood {
        stood::Stood::Held => Stood::Held,
        stood::Stood::Untold => Stood::Untold,
        stood::Stood::At(address) => Stood::At(address),
        stood::Stood::Locked(lockup) => Stood::Locked {
            first: exception(lockup.first),
            later: exception(lockup.later),
        },
    }
}

/// How the start before this one ended, as the evidence says it.
fn end(end: &start::End<Trapped>) -> End {
    match end {
        start::End::Unrecorded => End::Unrecorded,
        start::End::Bootstrap { stage, refused } => End::Bootstrap {
            stage: named(stage.name()),
            refused: refused.map(|why| RefusedStep {
                table: why.table,
                step: why.step,
                reason: why.reason,
            }),
        },
        start::End::Panic(record) => End::Panic(PlatformPanic {
            hart: record.hart,
            in_interrupt: record.in_interrupt,
            interrupted_pc: record.interrupted_pc,
            // At most 48 bytes, the protocol's bound.
            file: record.file().try_into().unwrap_or_default(),
            line: record.line,
            column: record.column,
        }),
        start::End::Exception((trap, seen)) => End::Exception(exception(trap, seen.as_ref())),
        start::End::InvalidHart { raw } => End::InvalidHart { raw: *raw },
        start::End::Fault(fault) => End::Fault {
            name: named(fault.reason.name()),
            hart: fault.hart,
            observations: fault.observations,
        },
        start::End::Refused(reason) => End::Refused {
            reason: named(reason.as_str()),
        },
        start::End::Program(reason) => End::Program {
            reason: named(reason.as_str()),
        },
        start::End::Restart => End::Restart,
    }
}

/// `text` as a name of the protocol's: every name of an end has at most its octets.
fn named<'t, N: TryFrom<&'t str> + Default>(text: &'t str) -> N {
    text.try_into().unwrap_or_default()
}

/// The previous start's CPU exception: the trap, and what the chip read after it.
fn exception(trap: &PreviousException, observed: Option<&exception::Observed>) -> ExceptionFault {
    ExceptionFault {
        trap: TrapState {
            // A hart number the runtime retained; never above one.
            hart: u8::try_from(trap.hart).unwrap_or(u8::MAX),
            mcause: trap.mcause,
            mepc: trap.mepc,
            mtval: trap.mtval,
            ra: trap.ra,
            sp: trap.sp,
            mscratch: trap.mscratch,
            failed_access: trap.failed_access,
        },
        observed: observed.map(|observed| TrapObservation {
            stopped: observed.stopped,
            mtvec: observed.mtvec,
            mtvt: observed.mtvt,
            pending: observed.pending,
        }),
    }
}

fn reset_reason(cause: ResetCause) -> ResetReason {
    let ResetCause::Named(cause) = cause else {
        return ResetReason::Other;
    };
    match cause {
        HpcoreResetCause::CoreSw => ResetReason::Software,
        HpcoreResetCause::CoreMwdt1 => ResetReason::MainWatchdog1,
        HpcoreResetCause::ChipPowerOn => ResetReason::PowerOn,
        HpcoreResetCause::SysBrownOut => ResetReason::Brownout,
        HpcoreResetCause::SysPwrGlitch => ResetReason::PowerGlitch,
        HpcoreResetCause::CoreMwdt0 => ResetReason::MainWatchdog0,
        HpcoreResetCause::CoreRwdt | HpcoreResetCause::CpuRwdt | HpcoreResetCause::SysRwdt => {
            ResetReason::RtcWatchdog
        }
        HpcoreResetCause::SysSuperWdt => ResetReason::SuperWatchdog,
        HpcoreResetCause::CoreUsbJtag | HpcoreResetCause::CoreUsbUart => ResetReason::UsbSerialJtag,
        HpcoreResetCause::CpuJtag => ResetReason::Jtag,
        HpcoreResetCause::CpuLockup => ResetReason::CpuLockup,
        _ => ResetReason::Other,
    }
}
