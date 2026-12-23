//! The HIL console over the chip's USB console on the
//! ESP32-S31: the one mount of probes and of images on the entry alike.

pub mod profile;

use oer_portable_records_diagnostics::{Name, name};
use oer_protocols_hil_agent::base::Intake;
use oer_protocols_hil_agent::console::{self, Writer};
use oer_protocols_hil_agent::serve::{Run, Serve};
use oer_protocols_hil_protocol::base::{
    BootEvidence, ExceptionFault, Fault, ImageKeySet, PlatformPanic, PostMortemCheckpoints,
    PostMortemSummary, ResetReason, TrapLine, TrapObservation, TrapState,
};
use oer_soc_espressif_esp32s31_composition::{
    console::Console,
    exception::Observed,
    reset_causes::{HpcoreResetCause, ResetCause},
};
use oer_soc_espressif_esp32s31_hal::{
    peripherals::entropy::{Entropy, EntropyError, EntropyRegisters},
    system::cycles::CycleCounter,
};
use oer_soc_espressif_family_platform_runtime::{panic::PanicRecord, trap::PreviousException};

/// What the console of an image is made of, all the image's: the writer's
/// place, what observes and what commands, split once at its composition.
pub struct Mount<'a, O, C> {
    pub writer: &'a mut Writer,
    pub observer: &'a mut O,
    pub commander: &'a mut C,
}

/// What the early USB writer dropped before the console took the
/// peripheral.
struct EarlyUsb;

impl console::Immediate for EarlyUsb {
    fn take_lost() -> u32 {
        oer_soc_espressif_esp32s31_composition::console::take_early_lost()
    }
}

/// What the image announces in its Hello: the keys of its services.
#[derive(Clone, Copy)]
pub struct Image {
    pub keys: ImageKeySet<'static>,
}

/// What the image read before its boot: the base module's boot evidence.
#[derive(Clone, Copy, Debug)]
pub struct Records {
    /// Why hart 0 left reset.
    pub reset_cause: ResetCause,
    /// The previous boot's panic, already printed and cleared.
    pub previous_panic: Option<PanicRecord>,
    /// The previous boot's CPU exception, with what the exception hook read
    /// after the stop when a record of it follows this trap.
    pub previous_exception: Option<(PreviousException, Option<Observed>)>,
}

/// The chip's console as the agent's transport.
struct Usb<'a>(&'a mut Console);

impl console::Transport for Usb<'_> {
    async fn receive<'p>(&mut self, place: &'p mut [u8]) -> &'p [u8] {
        self.0.receive(place).await
    }

    async fn send(&mut self, bytes: &[u8]) {
        self.0.send(bytes).await;
    }
}

/// This boot's identity, by which the host tells one boot from another: two words of
/// the generator, never zero, which the link keeps for itself.
///
/// # Errors
/// `boot-identity`: the generator's health test failed, and its flag stays set until
/// the next boot resets it, so that nothing is asked twice. The image ends by it: a
/// stand whose boots cannot be told apart gives wrong verdicts.
pub fn boot_identity(entropy: EntropyRegisters, cycles: CycleCounter) -> Result<u64, Name<32>> {
    let mut words = Entropy::new(entropy, cycles);
    let mut word = || {
        words
            .random()
            .map_err(|EntropyError::HealthTest| name!("boot-identity"; 32))
    };
    Ok((u64::from(word()?) << 32 | u64::from(word()?)).max(1))
}

/// Serve the host over `console` (the chip's, or a probe's own of its type)
/// until the chip resets: the base
/// module from this boot's identity `boot` and `records`, the observations
/// of the image's services set `R` on `mount`'s observing value in the step
/// that decoded them, and its commands on the commanding value, one at a
/// time. It ends for nothing but a command whose answer asks for a trap: here, once
/// written whole, on an illegal instruction: the runtime's exception path records the
/// exception and resets, and the next boot serves the record as its
/// post-mortem.
pub async fn serve<R, O, D>(
    console: &mut Console,
    boot: u64,
    records: &Records,
    image: Image,
    mount: Mount<'_, O, D>,
) -> !
where
    R: Serve<O>,
    R::Command: Run<D>,
{
    let intake = Intake::new(
        boot,
        image.keys,
        oer_soc_espressif_family_platform_runtime::layout::payload_crc32(),
    );
    let platform = Platform(records);
    let Mount {
        writer,
        observer,
        commander,
    } = mount;
    let _trap = console::run::<EarlyUsb, R, O, D, _>(
        writer,
        observer,
        commander,
        boot,
        &mut Usb(console),
        &intake,
        &platform,
    )
    .await;
    oer_portable_machine_riscv::illegal_instruction()
}

/// The boot evidence the base module serves, as the image read it.
struct Platform<'a>(&'a Records);

impl oer_protocols_hil_agent::base::Platform for Platform<'_> {
    fn boot_evidence(&self) -> BootEvidence {
        let cause = self.0.reset_cause;
        BootEvidence {
            reset_reason: reset_reason(cause),
            raw_reset_reason: cause.code().to_u8(),
            post_mortem: self
                .0
                .previous_exception
                .as_ref()
                .map(|(trap, observed)| post_mortem(trap, observed.as_ref())),
            platform_panic: self.0.previous_panic.as_ref().map(|record| PlatformPanic {
                hart: record.hart,
                in_interrupt: record.in_interrupt,
                interrupted_pc: record.interrupted_pc,
                // At most 48 bytes, the protocol's bound.
                file: record.file().try_into().unwrap_or_default(),
                line: record.line,
                column: record.column,
            }),
        }
    }

    /// The image printed and cleared the previous boot's panic before the
    /// boot.
    fn boot_evidence_written(&self) {}

    /// Every page is empty: the post-mortem of an exception holds no
    /// checkpoints.
    fn post_mortem_checkpoints(&self, first: u8) -> PostMortemCheckpoints {
        PostMortemCheckpoints {
            first,
            checkpoints: Default::default(),
        }
    }
}

/// The previous boot's exception as the base module's post-mortem: the one
/// boot that wrote it, no checkpoints.
fn post_mortem(trap: &PreviousException, observed: Option<&Observed>) -> PostMortemSummary {
    PostMortemSummary {
        boot_count: 1,
        checkpoints: 0,
        fault: Some(Fault::Exception(ExceptionFault {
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
                line: observed.line.map(|line| TrapLine {
                    vector: line.vector,
                    slot: line.slot,
                    state: line.state,
                    routed: line.routed,
                }),
            }),
        })),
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
