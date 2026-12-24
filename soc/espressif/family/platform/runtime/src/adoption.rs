//! Stage-two adoption, over the same driver API isolated verifiers use.
use crate::{Adopted, BootError};
use oer_soc_espressif_family_boot::adoption::{self as driver, Port};
use oer_soc_espressif_family_interrupt_table::Controller;

/// Chip composition of the driver's hardware output and the boot hart's
/// interrupt grant, which only the boot hart's handoff makes into the
/// runtime's controller.
pub trait Binding {
    type Platform: oer_soc_espressif_family_contracts_platform::EarlyText;
    type Driver: Port;
    type Hardware;
    /// The boot hart's interrupt grant: its route bank and its own local
    /// interrupt controller's parts, inert until its handoff.
    type Interrupts;
    type Controller: Controller;

    fn split(parts: <Self::Driver as Port>::Output) -> (Self::Hardware, Self::Interrupts);

    /// Make the boot hart's controller from its grant, for the proof that the code
    /// runs on it.
    fn controller(
        interrupts: Self::Interrupts,
        hart: oer_portable_machine_riscv::OnHart<{ crate::DEFAULT_HART }>,
    ) -> Self::Controller;

    /// Print what the image's hook read after the last start's `exception`, before the
    /// runtime prints the exception itself. Octets that are none of the image's say nothing.
    ///
    /// # Errors
    ///
    /// A line was refused: the record stays, with what was read, for the next start.
    fn report_beside(
        exception: &crate::trap::PreviousException,
        read: &[u8],
    ) -> Result<(), Refused>;
}

/// The console did not take a line of a report whole, so what it reports stays.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Refused;

/// A fully adopted runtime. Only the runner constructs one, after driver
/// initialization and the interrupt context have both succeeded.
#[must_use = "the runtime retains the platform owners"]
pub struct Runtime<H, C: Controller, T: oer_soc_espressif_family_interrupt_table::Table> {
    hardware: H,
    interrupts: Adopted<C, T>,
}

impl<H, C: Controller, T: oer_soc_espressif_family_interrupt_table::Table> Runtime<H, C, T> {
    pub fn into_parts(self) -> (H, Adopted<C, T>) {
        (self.hardware, self.interrupts)
    }
}

/// Why the bootstrap's ground was not taken over.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// The bootstrap left no rate of the slow clock, or one no hold can be counted at.
    SlowClock(driver::NoSlowClock),
    /// The CPU's clock is one no settle can be counted on.
    CpuClock(driver::UnsupportedCpuClock),
    Context(BootError),
}

impl Error {
    pub const fn name(self) -> oer_portable_records_diagnostics::Name<32> {
        match self {
            Self::SlowClock(driver::NoSlowClock) => {
                oer_portable_records_diagnostics::name!("slow-clock-rate-unknown"; 32)
            }
            Self::CpuClock(driver::UnsupportedCpuClock::UnknownRate) => {
                oer_portable_records_diagnostics::name!("cpu-clock-rate-unknown"; 32)
            }
            Self::CpuClock(driver::UnsupportedCpuClock::FractionalDivider) => {
                oer_portable_records_diagnostics::name!("cpu-clock-fractional"; 32)
            }
            Self::Context(error) => error.name(),
        }
    }
}

/// Adopt hardware, then report the previous boot's fault and install the image's interrupt context. Interrupts stay disabled.
///
/// `arm_watchdogs` is the chip's arming step of its watchdogs, which the driver runs in
/// its order, after the core control and before anything that can refuse.
/// `before_adoption` takes the hardware once the console and the watchdogs run
/// and before the interrupt context: there an image reports how it started, and
/// answers what of the hardware it keeps.
#[cfg(target_arch = "riscv32")]
pub fn run<B: Binding, H, T: oer_soc_espressif_family_interrupt_table::Table>(
    entered: crate::Entered<B::Platform>,
    owners: driver::Owners<B::Driver>,
    arm_watchdogs: impl FnOnce(
        <B::Driver as Port>::Watchdogs,
    ) -> Result<<B::Driver as Port>::ArmedWatchdogs, driver::NoSlowClock>,
    table: T,
    before_adoption: impl FnOnce(B::Hardware) -> H,
) -> Result<Runtime<H, B::Controller, T>, Error> {
    complete::<B, _, _>(owners, arm_watchdogs, before_adoption, |interrupts| {
        entered.adopt(table, interrupts, B::controller, B::report_beside)
    })
}

// The injectable continuation is private: only the real hand-over's path above
// can publish a Runtime outside this crate. Host tests exercise this same order.
fn complete<B: Binding, H, T: oer_soc_espressif_family_interrupt_table::Table>(
    owners: driver::Owners<B::Driver>,
    arm_watchdogs: impl FnOnce(
        <B::Driver as Port>::Watchdogs,
    ) -> Result<<B::Driver as Port>::ArmedWatchdogs, driver::NoSlowClock>,
    before_adoption: impl FnOnce(B::Hardware) -> H,
    adopt: impl FnOnce(B::Interrupts) -> Result<Adopted<B::Controller, T>, BootError>,
) -> Result<Runtime<H, B::Controller, T>, Error> {
    let parts = driver::initialize(owners, arm_watchdogs).map_err(|refused| match refused {
        driver::Unadopted::SlowClock(none) => Error::SlowClock(none),
        driver::Unadopted::CpuClock(unsupported) => Error::CpuClock(unsupported),
    })?;
    let (hardware, grant) = B::split(parts);
    let hardware = before_adoption(hardware);
    let interrupts = adopt(grant).map_err(Error::Context)?;
    Ok(Runtime {
        hardware,
        interrupts,
    })
}

#[cfg(test)]
mod tests;
