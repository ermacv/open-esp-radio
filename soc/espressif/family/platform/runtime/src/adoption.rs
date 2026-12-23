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

    /// The chip's arming step of its watchdogs, which the driver runs in
    /// its order, after the debug status and before the port's finish.
    fn arm_watchdogs(
        watchdogs: <Self::Driver as Port>::Watchdogs,
    ) -> <Self::Driver as Port>::ArmedWatchdogs;

    fn split(parts: <Self::Driver as Port>::Output) -> (Self::Hardware, Self::Interrupts);

    /// Make the boot hart's controller from its grant, on the boot hart.
    ///
    /// # Errors
    ///
    /// [`ForeignHart`](oer_soc_espressif_family_contracts_platform::ForeignHart) on another
    /// hart; nothing is written.
    fn controller(
        interrupts: Self::Interrupts,
    ) -> Result<Self::Controller, oer_soc_espressif_family_contracts_platform::ForeignHart>;
}

/// A fully adopted runtime. Only the runner constructs one, after driver
/// initialization and mapping/context adoption have both succeeded.
#[must_use = "the runtime retains the adopted mapping and platform owners"]
pub struct Runtime<H, C: Controller, T: oer_soc_espressif_family_interrupt_table::Table, M> {
    hardware: H,
    mapping: M,
    interrupts: Adopted<C, T>,
}

impl<H, C: Controller, T: oer_soc_espressif_family_interrupt_table::Table, M> Runtime<H, C, T, M> {
    pub fn into_parts(self) -> (H, M, Adopted<C, T>) {
        (self.hardware, self.mapping, self.interrupts)
    }
}

/// An unchanged driver installation error or an interrupt-admission refusal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Initialization(driver::InitError),
    Context(BootError),
}

impl Error {
    pub const fn name(self) -> oer_portable_records_diagnostics::Name<32> {
        match self {
            Self::Initialization(driver::InitError::ConsoleInstalled) => {
                oer_portable_records_diagnostics::name!("console-installed"; 32)
            }
            Self::Initialization(driver::InitError::CoreControlInstalled) => {
                oer_portable_records_diagnostics::name!("core-control-installed"; 32)
            }
            Self::Initialization(driver::InitError::DebugStatusPublished) => {
                oer_portable_records_diagnostics::name!("debug-status-published"; 32)
            }
            Self::Initialization(driver::InitError::CpuClock(
                driver::UnsupportedCpuClock::UnknownRate,
            )) => oer_portable_records_diagnostics::name!("cpu-clock-rate-unknown"; 32),
            Self::Initialization(driver::InitError::CpuClock(
                driver::UnsupportedCpuClock::FractionalDivider,
            )) => oer_portable_records_diagnostics::name!("cpu-clock-fractional"; 32),
            Self::Context(error) => error.name(),
        }
    }
}

/// Adopt hardware, then report the previous boot's fault, accept the existing PSRAM
/// mapping and install the image's interrupt context. Interrupts stay disabled.
///
/// `before_adoption` takes the hardware once the console and the watchdogs run
/// and before the mapping is adopted: there an image reports how it started, and
/// answers what of the hardware it keeps.
#[cfg(target_arch = "riscv32")]
pub fn run<
    B: Binding,
    Board: crate::AdoptsBootstrapMapping,
    H,
    T: oer_soc_espressif_family_interrupt_table::Table,
>(
    handoff: crate::Handoff<B::Platform>,
    owners: driver::Owners<B::Driver>,
    table: T,
    board: Board,
    before_adoption: impl FnOnce(B::Hardware) -> H,
) -> Result<Runtime<H, B::Controller, T, Board::Mapping>, Error> {
    complete::<B, _, _, _>(owners, before_adoption, |interrupts| {
        handoff.adopt(table, interrupts, B::controller, board)
    })
}

// The injectable continuation is private: only the real Handoff path above
// can publish a Runtime outside this crate. Host tests exercise this same order.
fn complete<B: Binding, H, T: oer_soc_espressif_family_interrupt_table::Table, M>(
    owners: driver::Owners<B::Driver>,
    before_adoption: impl FnOnce(B::Hardware) -> H,
    adopt: impl FnOnce(B::Interrupts) -> Result<(M, Adopted<B::Controller, T>), BootError>,
) -> Result<Runtime<H, B::Controller, T, M>, Error> {
    let parts = driver::initialize(owners, B::arm_watchdogs).map_err(Error::Initialization)?;
    let (hardware, grant) = B::split(parts);
    let hardware = before_adoption(hardware);
    let (mapping, interrupts) = adopt(grant).map_err(Error::Context)?;
    Ok(Runtime {
        hardware,
        mapping,
        interrupts,
    })
}

#[cfg(test)]
mod tests;
