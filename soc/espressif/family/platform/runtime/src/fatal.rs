//! The image's fatal paths: a hart that ends ([`fatal_halt`]) and the chip's
//! reset ([`reset`]), over the image's platform `P`
//! ([`Platform`](oer_soc_espressif_family_contracts_platform::Platform): the chip HAL's port).
//!
//! The platform masks the hart's interrupts (the CLIC threshold at its
//! maximum, then `mstatus.MIE` clear) before lending its proof
//! (`Platform::Fatal`) to what follows: with it a path may stop the other
//! hart before the reset (`Platform::stop_the_world`, which gives no right
//! to another owner's block), and the chip resets through the platform
//! (`Platform::software_reset`).
//!
//! A row of failures ends now and then in the widest reset, since what fails may lie in what
//! the software's reset leaves ([`crate::starts`]). The watchdog that makes it is another owner's
//! here, so the path asks the next start for it, by the boot's stage word, and resets as
//! ever. That start has the watchdog and makes the reset before it does anything else.

#[cfg(target_arch = "riscv32")]
use crate::last::Said;
#[cfg(target_arch = "riscv32")]
use crate::retained_fault::{Ends, Taken, holding};
#[cfg(target_arch = "riscv32")]
use oer_portable_records_diagnostics::Name;
#[cfg(target_arch = "riscv32")]
use oer_soc_espressif_family_contracts_platform::{AwaitWatchdog, InvalidHart, Platform};

/// End this hart in a fatal path: mask its interrupts for good, lend
/// `fatal_path` the proof, then wait for good. Boot failures use
/// [`boot_failure`] to record and explicitly reset. The other hart keeps running
/// unless `fatal_path` stopped it. A path on a hart outside the chip's
/// geometry records the invalid hart and resets instead.
#[cfg(target_arch = "riscv32")]
pub fn fatal_halt<P: Platform>(
    fatal_path: impl for<'a> FnOnce(&crate::retained_fault::Claim<'_>, P::Fatal<'a>),
) -> ! {
    P::fatal(|fatal| {
        let claim = match crate::retained_fault::claim(Ends::Halt) {
            Ok(claim) => claim,
            Err(taken) => return reset_unclaimed::<P>(fatal, taken),
        };
        if P::fatal_hart(&fatal).is_err() {
            reset_claimed_with::<P, _>(fatal, &claim, |_, _| ());
        } else {
            fatal_path(&claim, fatal);
        }
    })
}

/// Reset the chip from a fatal path that records its state first: mask this
/// hart's interrupts for good, stop the other hart
/// (`Platform::stop_the_world`) and give `record` the stop, or why there is
/// none, then reset as [`reset`] does, with what `record` gives held until then. Under the stop the image's router
/// writes no more, so a record reads the interrupt controller as the hardware
/// holds it.
#[cfg(target_arch = "riscv32")]
pub fn reset_recording<P: Platform, R>(
    record: impl for<'a, 'b> FnOnce(
        &crate::retained_fault::Claim<'_>,
        Result<&'b P::Stop<'a>, P::StopError>,
    ) -> R,
) -> ! {
    P::fatal(|fatal| reset_recording_with::<P, _>(fatal, record))
}

#[cfg(target_arch = "riscv32")]
fn reset_recording_with<P: Platform, R>(
    fatal: P::Fatal<'_>,
    record: impl for<'a, 'b> FnOnce(
        &crate::retained_fault::Claim<'_>,
        Result<&'b P::Stop<'a>, P::StopError>,
    ) -> R,
) {
    let claim = match crate::retained_fault::claim(Ends::Reset) {
        Ok(claim) => claim,
        Err(taken) => return reset_unclaimed::<P>(fatal, taken),
    };
    reset_claimed_with::<P, _>(fatal, &claim, record);
}

#[cfg(target_arch = "riscv32")]
pub(crate) fn reset_claimed<P: Platform, R>(
    claim: &crate::retained_fault::Claim<'_>,
    record: impl for<'a, 'b> FnOnce(
        &crate::retained_fault::Claim<'_>,
        Result<&'b P::Stop<'a>, P::StopError>,
    ) -> R,
) -> ! {
    P::fatal(|fatal| reset_claimed_with::<P, _>(fatal, claim, record))
}

/// The end of a path that did not get this boot's terminal. One that the other hart's
/// reset ends does nothing: it returns, and its hart halts, masked. Any other resets the
/// chip itself, and the record that lies there stays.
#[cfg(target_arch = "riscv32")]
pub(crate) fn reset_unclaimed<P: Platform>(fatal: P::Fatal<'_>, taken: Taken) {
    match taken {
        Taken::Awaited => {}
        Taken::Unawaited => reset_platform_once::<P>(fatal),
    }
}

/// `record`'s own record is held until the reset, with whatever else it gives.
#[cfg(target_arch = "riscv32")]
pub(crate) fn reset_claimed_with<P: Platform, R>(
    fatal: P::Fatal<'_>,
    claim: &crate::retained_fault::Claim<'_>,
    record: impl for<'a, 'b> FnOnce(
        &crate::retained_fault::Claim<'_>,
        Result<&'b P::Stop<'a>, P::StopError>,
    ) -> R,
) {
    let hart = P::fatal_hart(&fatal);
    let reset = || {
        let stop = P::stop_the_world(&fatal);
        let recorded = record(claim, stop.as_ref().map_err(|error| *error));
        drop(stop);
        holding(recorded, || reset_platform_once::<P>(fatal));
    };
    match hart {
        Ok(_) => reset(),
        Err(InvalidHart { raw }) => crate::panic::with_invalid_hart_record(claim, raw, reset),
    }
}

/// Reset the chip from a fatal path that records nothing
/// ([`reset_recording`]): mask this hart's interrupts for good, stop the
/// other hart, then the platform's software reset, which restores what the
/// boot ROM needs and triggers the system reset through the owned PAC words.
/// A path that cannot hold the core-control words (`AwaitWatchdog`) halts
/// its masked hart until the RTC watchdog the image armed when it took its
/// watchdogs resets the chip.
#[cfg(target_arch = "riscv32")]
pub fn reset<P: Platform>() -> ! {
    reset_recording::<P, _>(|_, _stop| ())
}

/// End a start that refused for `reason`: record it before any console output or the
/// peer's stop, let `report` say it, then reset the chip. The platform's reset leaves the
/// watchdog as it is, and an unavailable reset owner leaves the chip to it: it is armed at
/// every step of a start, by the bootstrap until the adoption arms the runtime's own.
#[cfg(target_arch = "riscv32")]
pub fn boot_failure<P: Platform>(reason: Name<32>, report: impl FnOnce()) -> ! {
    end::<P>(Said::Refused(reason), report)
}

/// End a running program by a fault of its own, `reason`: as [`boot_failure`], and told
/// apart from it by the next start.
#[cfg(target_arch = "riscv32")]
pub fn program_fault<P: Platform>(reason: Name<32>, report: impl FnOnce()) -> ! {
    end::<P>(Said::Program(reason), report)
}

/// Restart the chip by a program's own word: no failure, so the next start is the first
/// of a new row.
#[cfg(target_arch = "riscv32")]
pub fn restart_chip<P: Platform>() -> ! {
    crate::starts::well();
    end::<P>(Said::Restart, || ())
}

#[cfg(target_arch = "riscv32")]
fn end<P: Platform>(said: Said, report: impl FnOnce()) -> ! {
    P::fatal(|fatal| {
        let claim = match crate::retained_fault::claim(Ends::Reset) {
            Ok(claim) => claim,
            Err(taken) => return reset_unclaimed::<P>(fatal, taken),
        };
        let (head, text) = said.record(oer_portable_machine_riscv::hart_id() as u32);
        let recorded = claim.record_by(&crate::panic::SLOT, head, |slot, head| {
            slot.write_text(head, text);
        });
        holding(recorded, || {
            report();
            reset_claimed_with::<P, _>(fatal, &claim, |_, _| ());
        });
    })
}

// A fault inside a panic's or a named end's path enters the exception's, which finds its own
// hart's claim and asks for the reset again. Only the first attempt touches the platform:
// where that attempt is what faulted, the second path returns to the platform's
// architectural halt, and the watchdog is left.
#[cfg(target_arch = "riscv32")]
pub(crate) fn reset_platform_once<P: Platform>(fatal: P::Fatal<'_>) {
    if crate::retained_fault::begin_reset() {
        crate::starts::failed();
        let AwaitWatchdog { reason: _ } = P::software_reset(fatal);
    }
}
