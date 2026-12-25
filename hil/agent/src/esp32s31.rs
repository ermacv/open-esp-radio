//! The HIL console over the chip's USB console on the
//! ESP32-S31: the one mount of probes and of images on `oer` alike.

pub mod profile;

use oer_portable_records_diagnostics::{Name, Tally, name};
use oer_protocols_hil_agent::evidence::{Beside, Boot, Observers};
use oer_protocols_hil_protocol::{
    BootEvidence, End, ExceptionFault, GetBootStatus, LockupException, PlatformPanic, ResetReason,
    Stood, TrapObservation, TrapState,
};
use oer_protocols_host_link_device::lanes::Lanes;
use oer_protocols_host_link_device::link::{self, Identity, Writer};
use oer_protocols_host_link_device::serve::{Run, Serve};
use oer_protocols_host_link_wire::{Table, base::ImageKeySet};
use oer_soc_espressif_esp32s31_composition::{
    console::Console,
    exception,
    platform::Entropy,
    reset_causes::{HpcoreResetCause, ResetCause},
    start::{self, Last, PreviousException, Trapped},
    stood,
};

/// What the console of an image is made of, all the image's: the writer's
/// place, what observes and what commands, split once at its composition, and
/// its lanes: [`Lanes::none`] of an image that logs nothing.
pub struct Mount<'a, O, C, const LANES: usize, const LINES: usize> {
    pub writer: &'a mut Writer,
    pub observer: &'a mut O,
    pub commander: &'a mut C,
    /// The link's ends of its log's lanes.
    pub lanes: &'a mut Lanes<'a, LANES, LINES>,
}

/// What the image announces in its Hello, the keys of its services, and who says that it is
/// well.
#[derive(Clone, Copy)]
pub struct Image {
    pub keys: ImageKeySet<'static>,
    pub well: SaysWell,
}

/// Who says that a start of the image is well: a start that nobody calls so is one more of its
/// row, and the second recorded failure of a row ends in the reset that takes the console away.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaysWell {
    /// The agent, with each request it answers: an image that serves the host is well.
    Agent,
    /// The image's own program, whose case is what comes of a row.
    Program,
}

/// This boot's identity, by which the host tells one boot from another: two words of
/// the generator, never zero, which the link keeps for itself.
///
/// # Errors
/// `boot-identity`: the generator's health test failed, and its flag stays set until
/// the next boot resets it, so that nothing is asked twice. The image ends by it: a
/// stand whose boots cannot be told apart gives wrong verdicts.
pub fn boot_identity(entropy: &mut Entropy) -> Result<u64, Name<32>> {
    let mut word = || entropy.random().map_err(|_| name!("boot-identity"; 32));
    Ok((u64::from(word()?) << 32 | u64::from(word()?)).max(1))
}

/// The chip's console as the link's stream.
struct Usb<'a, 'd>(&'a mut Console<'d>);

impl link::Transport for Usb<'_, '_> {
    async fn receive<'p>(&mut self, place: &'p mut [u8]) -> &'p [u8] {
        self.0.receive(place).await
    }

    async fn send(&mut self, bytes: &[u8]) {
        self.0.send(bytes).await;
    }

    fn take_before(&mut self) -> Tally {
        self.0.take_before()
    }
}

/// Serve the host over `console` (the chip's, or a probe's own of its type)
/// until the chip resets: who the image is,
/// from this boot's identity `boot`, and how the `last` ended, the observations
/// of the image's services set `R` on `mount`'s observing value in the step
/// that decoded them, and its commands on the commanding value, one at a
/// time. It ends for nothing but a command whose answer asks for a trap: here, once
/// written whole, on an illegal instruction: the runtime's exception path records the
/// exception and resets, and the next boot tells it as the last end.
pub async fn serve<R, O, D, const LANES: usize, const LINES: usize>(
    console: &mut Console<'_>,
    boot: u64,
    last: &Last,
    image: Image,
    mount: Mount<'_, O, D, LANES, LINES>,
) -> !
where
    R: Serve<O>,
    R::Command: Run<D>,
{
    let identity = Identity {
        boot,
        // Without a number of its own a start is told by its boot's identity alone.
        start: oer_soc_espressif_family_platform_runtime::starts::this()
            .map_or(0, |start| start.get().to_le_bytes()[0]),
        image: oer_soc_espressif_family_platform_runtime::layout::payload_crc32(),
        table: Table(oer_soc_espressif_family_platform_runtime::layout::texts_name()),
        keys: image.keys,
    };
    let Mount {
        writer,
        observer,
        commander,
        lanes,
    } = mount;
    let mut observers = Observers {
        boot: Observed { last },
        own: observer,
    };
    let _trap = link::run::<Beside<R>, _, D, _, LANES, LINES>(
        writer,
        &mut observers,
        commander,
        &mut Usb(console),
        &identity,
        &image.well,
        lanes,
    )
    .await;
    oer_portable_machine_riscv::illegal_instruction()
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
}

impl link::Program for SaysWell {
    fn answered(&self) {
        match self {
            Self::Agent => oer_soc_espressif_family_platform_runtime::starts::well(),
            Self::Program => {}
        }
    }
}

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
        start::End::Bootstrap(stage) => End::Bootstrap {
            stage: named(stage.name()),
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

/// The previous start's CPU exception: the trap, and what the hook read after it.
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
