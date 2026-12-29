//! What the probe's fatal paths go over: the chip's platform, which may fail inside.

use core::sync::atomic::{AtomicBool, Ordering::Relaxed};
use oer_soc_espressif_esp32s31_hal::system::{cores::StopError, platform::Port};
use oer_soc_espressif_family_contracts_platform::{AwaitWatchdog, Hart, InvalidHart, Platform};
use oer_soc_espressif_family_interrupt_table::Unserved;

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// Whether the next exception's reading of the interrupt blocks raises another.
    static AGAIN: AtomicBool = AtomicBool::new(false), in critical_data "hart_1_again";
    /// Whether a fatal path is refused the stop of the other hart.
    static REFUSES: AtomicBool = AtomicBool::new(false), in critical_data "hart_1_again";
}

/// Have the next exception raise another inside its handler, which has stopped the other hart by
/// then.
pub fn trap_again() {
    // ORDERING: Relaxed: the question that has hart 1 trap goes behind it, by a hand-over that
    // orders what came before.
    AGAIN.store(true, Relaxed);
}

/// Have the next fatal path of this hart refused the other hart's stop.
pub fn refuse_the_stop() {
    // ORDERING: Relaxed: the fatal path that reads it runs on this hart.
    REFUSES.store(true, Relaxed);
}

/// The chip's platform in all but two: it may fail as it reads the interrupt blocks, behind the
/// record of an exception and the stop of the other hart, and it may refuse that stop.
pub struct Twice;

impl Platform for Twice {
    type Fatal<'a> = <Port as Platform>::Fatal<'a>;
    type Stop<'a> = <Port as Platform>::Stop<'a>;
    type StopError = <Port as Platform>::StopError;
    type Observed = <Port as Platform>::Observed;

    #[inline(always)]
    fn fatal(path: impl for<'a> FnOnce(Self::Fatal<'a>)) -> ! {
        <Port as Platform>::fatal(path)
    }

    #[inline(always)]
    fn fatal_hart(fatal: &Self::Fatal<'_>) -> Result<Hart, InvalidHart> {
        Port::fatal_hart(fatal)
    }

    #[inline(always)]
    fn stop_the_world<'a>(fatal: &Self::Fatal<'a>) -> Result<Self::Stop<'a>, Self::StopError> {
        // ORDERING: Relaxed: as `refuse_the_stop` says.
        if REFUSES.load(Relaxed) {
            return Err(StopError::Busy);
        }
        Port::stop_the_world(fatal)
    }

    #[inline(always)]
    fn failed_access(mcause: u32) -> Option<u32> {
        Port::failed_access(mcause)
    }

    #[inline(always)]
    fn observe(stop: Result<&Self::Stop<'_>, Self::StopError>) -> Self::Observed {
        // ORDERING: Relaxed: as `trap_again` says.
        if AGAIN.load(Relaxed) {
            oer_portable_machine_riscv::illegal_instruction()
        }
        Port::observe(stop)
    }

    #[inline(always)]
    fn close_unserved(entered: &Unserved<'_>) {
        Port::close_unserved(entered);
    }

    #[inline(always)]
    fn software_reset(fatal: Self::Fatal<'_>) -> AwaitWatchdog<Self::StopError> {
        Port::software_reset(fatal)
    }
}
