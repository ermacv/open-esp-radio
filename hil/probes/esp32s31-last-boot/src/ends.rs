//! What the probe's fatal paths go over: the chip's platform, which may fail inside.

use core::sync::atomic::{AtomicBool, Ordering};

use oer_hil_services_last_boot::Window;
use oer_soc_espressif_esp32s31_hal::system::platform::Port;
use oer_soc_espressif_family_contracts_platform::{AwaitWatchdog, Hart, InvalidHart, Platform};
use oer_soc_espressif_family_interrupt_table::Unserved;

oer_soc_espressif_family_platform_runtime::placed_static! {
    /// Whether the next exception's reading of the interrupt blocks raises another.
    static AGAIN: AtomicBool = AtomicBool::new(false), in critical_data "last_boot";
}

/// Have the next exception raise another inside its handler.
pub fn trap_again() {
    // ORDERING: Relaxed: the handler that reads it runs on this hart.
    AGAIN.store(true, Ordering::Relaxed);
}

/// The chip's platform in all but one: it may fail as it reads the interrupt blocks, behind the
/// record of an exception and the stop of the other hart.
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
        Port::stop_the_world(fatal)
    }

    #[inline(always)]
    fn failed_access(mcause: u32) -> Option<u32> {
        Port::failed_access(mcause)
    }

    #[inline(always)]
    fn observe(stop: Result<&Self::Stop<'_>, Self::StopError>) -> Self::Observed {
        // ORDERING: Relaxed: this hart stored it before the exception.
        if AGAIN.load(Ordering::Relaxed) {
            // At an address, of a cause and with a value of its own, by which the record of a
            // lock-up tells which of the two is the later.
            crate::unmapped::load(Window::Psram);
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
