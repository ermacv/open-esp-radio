//! The family platform contracts on this chip (`oer-soc-espressif-family-contracts-platform`),
//! implemented by [`Port`]: the early console writer, the fatal path
//! ([`crate::system::cores`]: the mask and its proof, the stop of the other hart and
//! the software reset, and what is read of the interrupt blocks between them, [`observed`]), each hart's own software interrupt line with its source and
//! its one right, the system timer's counter, and the debug read selected by a
//! checked hart identity.

use crate::system::root::rights::{ClockCounter, Cpu0Line, Cpu1Line, DebugStatus};
use oer_portable_machine_mmio::{InterruptSource, SourceNumber};
use oer_portable_memory_placement::{OnceValue, Right};
use oer_soc_espressif_esp32s31_pac::ownership::DebugPeripherals;
use oer_soc_espressif_family_contracts_platform as port;

use crate::peripherals::{
    bus_monitor::Debugger,
    software_interrupt::{FromCpu0, FromCpu0Irq, FromCpu1, FromCpu1Irq, WakeLine},
    system_timer::SystimerCounter,
};
use crate::system::cores;
use crate::system::platform::{Hart, observed};

/// The chip's implementation of the family platform contracts.
pub struct Port;

/// The port's hart geometry is the PAC's: both come from the same facts.
const _: () = {
    if !port::BOOT_HART
        .id()
        .is(crate::system::platform::BOOT_HART.id())
    {
        panic!("the port's boot hart is the PAC's");
    }
};

/// The PAC's identity of a checked port hart. The selection type-checks
/// only while both geometries hold the same hart count.
#[inline(always)]
fn hart(hart: port::Hart) -> Hart {
    *hart.at(&Hart::ALL)
}

oer_soc_espressif_family_contracts_layout::uncached_static! {
    /// Per-hart debug status, published once by adoption of the reset root's
    /// parts ([`publish_debug_status`]), before any executor exists. The chip's reset asks it.
    static DEBUG: OnceValue<Debugger, Right<DebugStatus>> = OnceValue::new(), shared, in "debug_status";
}

/// Publish the per-hart debug status for [`Port::debugger_connected`], from
/// the root's partition.
pub(crate) fn publish_debug_status(peripherals: DebugPeripherals, right: Right<DebugStatus>) {
    DEBUG
        .shared()
        .fill(right, Debugger::new(peripherals.debug_mode_status));
}

/// The port's identity of a checked PAC hart; like [`hart`], it type-checks
/// only while both geometries hold the same hart count.
#[inline(always)]
fn port_hart(hart: Hart) -> port::Hart {
    *hart.at(&port::Hart::ALL)
}

impl port::Platform for Port {
    type Fatal<'a> = cores::Fatal<'a>;
    type Stop<'a> = cores::StopTheWorld<'a>;
    type StopError = cores::StopError;
    type Observed = observed::Words;

    #[inline(always)]
    fn fatal(path: impl for<'a> FnOnce(Self::Fatal<'a>)) -> ! {
        cores::fatal(path)
    }

    #[inline(always)]
    fn fatal_hart(fatal: &Self::Fatal<'_>) -> Result<port::Hart, port::InvalidHart> {
        fatal
            .hart()
            .map(port_hart)
            .map_err(|cores::Fault::InvalidHart { raw }| port::InvalidHart { raw })
    }

    #[inline(always)]
    fn stop_the_world<'a>(fatal: &Self::Fatal<'a>) -> Result<Self::Stop<'a>, Self::StopError> {
        cores::stop_the_world(fatal)
    }

    #[inline(always)]
    fn failed_access(mcause: u32) -> Option<u32> {
        super::failed_access::Refused::read().first(mcause)
    }

    #[inline(always)]
    fn observe(stop: Result<&Self::Stop<'_>, Self::StopError>) -> Self::Observed {
        observed::Observed::read(&stop).into()
    }

    #[inline(always)]
    fn close_unserved(_entered: &oer_soc_espressif_family_interrupt_table::Unserved<'_>) {
        #[cfg(target_arch = "riscv32")]
        super::interrupt_controller::close_unserved(_entered);
    }

    #[inline(always)]
    fn software_reset(fatal: Self::Fatal<'_>) -> port::AwaitWatchdog<Self::StopError> {
        let cores::AwaitWatchdog { reason, rom_clock } = cores::software_reset(fatal);
        port::AwaitWatchdog { reason, rom_clock }
    }
}

impl port::SecondaryStart for Port {
    type Cores = cores::Cores;
    const HART: oer_portable_machine_riscv::HartId = Self::OnHart::HART;
    type Permit = cores::LaunchPermit;
    type StartError = cores::CoresError;
    type Interrupts = crate::system::platform::Hart1Grant;
    type OnHart = oer_portable_machine_riscv::OnHart<1>;
    type Controller = crate::system::platform::Hart1Controller;

    #[inline(always)]
    fn release(
        cores: &mut cores::Cores,
        permit: cores::LaunchPermit,
        entry: port::SecondaryEntry,
    ) -> Result<Self::Interrupts, cores::CoresError> {
        cores.start_secondary(permit, entry)
    }

    #[inline(always)]
    fn retire_boot_word(cores: &mut cores::Cores) -> Result<(), cores::CoresError> {
        cores.retire_boot_word()
    }

    #[inline(always)]
    fn observations(error: cores::CoresError) -> [u32; 3] {
        error.observations()
    }

    fn controller(interrupts: Self::Interrupts, hart: Self::OnHart) -> Self::Controller {
        interrupts.into_controller(hart)
    }
}

impl port::ExecutorPlatform for Port {
    type Line0 = WakeLine<FromCpu0>;
    const SOURCE0: SourceNumber = FromCpu0Irq::SOURCE;
    type Line0Right = Right<Cpu0Line>;
    type Line1 = WakeLine<FromCpu1>;
    const SOURCE1: SourceNumber = FromCpu1Irq::SOURCE;
    type Line1Right = Right<Cpu1Line>;
    type Counter = SystimerCounter;
    type CounterRight = Right<ClockCounter>;

    /// Whether a debugger is attached to the checked hart: its debug module is
    /// active, so a wait for an interrupt would stall the debugger's
    /// access. The stage-two root publishes the status before any executor
    /// can wait; unpublished, no debugger is known.
    #[inline(always)]
    fn debugger_connected(hart: port::Hart) -> bool {
        DEBUG
            .shared()
            .get()
            .is_some_and(|debugger| debugger.attached(self::hart(hart)))
    }
}

#[cfg(test)]
mod tests {
    use super::Port;
    use oer_soc_espressif_esp32s31_pac::Interrupt;
    use oer_soc_espressif_family_contracts_platform::ExecutorPlatform;

    #[test]
    fn the_sources_are_the_pac_s_interrupts() {
        assert_eq!(
            [Port::SOURCE0, Port::SOURCE1],
            [
                Interrupt::CPU_INTR_FROM_CPU_0.source(),
                Interrupt::CPU_INTR_FROM_CPU_1.source(),
            ]
        );
    }

    #[test]
    fn every_port_hart_is_the_pac_hart_of_its_index() {
        for (port, pac) in oer_soc_espressif_family_contracts_platform::Hart::ALL
            .into_iter()
            .zip(crate::system::platform::Hart::ALL)
        {
            assert_eq!(super::hart(port), pac);
            assert_eq!(super::port_hart(pac), port);
            assert_eq!(port.get(), pac.get());
        }
    }

    #[test]
    fn nothing_is_observed_before_the_banks_are_published() {
        // The host test binary never splits the root's interrupt matrix.
        for hart in oer_soc_espressif_family_contracts_platform::Hart::ALL {
            let pending = crate::system::platform::interrupt_controller::pending(super::hart(hart));
            assert!(pending.iter().all(|word| *word == 0));
            assert!(!Port::debugger_connected(hart));
        }
    }
}
