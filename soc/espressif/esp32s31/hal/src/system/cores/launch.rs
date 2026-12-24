//! A secondary hart's release: the runtime root's one-shot [`LaunchPermit`]
//! and the steps of [`Cores::start_secondary`](super::Cores::start_secondary).
//!
//! The permit holds what nothing else may touch while the hart starts: hart
//! 1's interrupt grant (its interrupt-matrix routes and its own CLIC's
//! parts), the retained wake-stub word the ROM consults on a secondary entry and the bus
//! monitor, whose recorder of the hart its reset takes down. Only
//! [`Root::into_runtime`](crate::system::root::Root::into_runtime) mints it, once.
//! The start consumes it, and gives the hart's grant for the staged runtime to hand to
//! the hart, which alone makes its controller from it.
//!
//! What our own bootstrap decided is not asked here: it left the hart held in its reset
//! with its boot word zero, and opened the instruction bus of every hart the image
//! declares. No other hart has an entry.

use oer_portable_machine_mmio::{At, Fence, Placement};
use oer_portable_memory_placement::ClaimCell;
use oer_portable_values_bounded::Index;
use oer_soc_espressif_esp32s31_pac::{
    clic::{Clic, ClicEnables, ClicObserver, ClicPending},
    instances, interrupt_core,
    lp_system_reg::LpWakeStub,
    ownership::SecondaryLaunchPeripherals,
};
use oer_soc_espressif_family_boot::drivers::cores::{self as driver, STALL_POLLS, Unconfirmed};
use oer_soc_espressif_family_contracts_platform::SecondaryEntry;

use super::{CoresError, Hart, SecondaryHart, operate};
use crate::peripherals::bus_monitor::BusMonitor;
use crate::system::platform::{
    Hart1Controller, Hart1Grant, Hart1Routes, HartLines, InterruptGrant, LineStores, RouteBank,
    core_control::CoreControlRegisters,
};

/// The runtime root's one-shot authority to start a secondary hart. Not
/// `Clone`; only the root mints it.
#[must_use = "dropping the permit permanently loses hart 1's routes"]
pub struct LaunchPermit<
    M: Placement = At<instances::InterruptCore1>,
    L: Placement = At<instances::LpSys>,
    K: Placement = At<instances::Clic>,
    G: LineStores<1> = HartLines<1>,
    B: Placement = At<instances::BusMonitor>,
> {
    interrupts: InterruptGrant<Hart1Routes<M>, 1, K, G>,
    wake_stub: LpWakeStub<L>,
    monitor: BusMonitor<B>,
}

impl LaunchPermit {
    /// The root's permit, from its one secondary-launch partition and hart
    /// 1's CLIC parts and pending bytes.
    pub(crate) fn new(
        peripherals: SecondaryLaunchPeripherals,
        clic: Clic,
        clic_observer: ClicObserver,
        clic_pending: &'static ClicPending<1>,
        clic_enables: &'static ClicEnables<1>,
        monitor: BusMonitor,
    ) -> Self {
        let SecondaryLaunchPeripherals {
            interrupt_core1,
            lp_wake_stub,
        } = peripherals;
        Self {
            interrupts: InterruptGrant::new(
                Hart1Routes::new(interrupt_core1),
                clic,
                Some(clic_observer),
                HartLines::new(clic_pending, clic_enables),
            ),
            wake_stub: lp_wake_stub,
            monitor,
        }
    }

    /// The bus monitor, for the boot hart's part of it and for what it keeps.
    pub const fn monitor(&mut self) -> &mut BusMonitor {
        &mut self.monitor
    }

    /// Hart 1's pend lines, over the pending bytes its grant holds: the
    /// image hands them to hart 1 with its parts.
    pub const fn pend_lines(&self) -> crate::system::platform::PendLines<'static, 1> {
        self.interrupts.pend_lines()
    }

    /// Hart 1's rows of table `T`, for whoever binds them on hart 0: a bind writes no
    /// register, and the lines are opened on hart 1 alone.
    pub fn rows<T: oer_soc_espressif_family_interrupt_table::Table>(
        &self,
    ) -> oer_soc_espressif_family_interrupt_table::Rows<Hart1Controller, 1, T> {
        self.interrupts.rows()
    }
}

/// The hart the permit is for.
const HART: SecondaryHart = {
    let [hart] = Hart::SECONDARIES;
    hart
};

/// The ordered start over `cell`'s words.
pub(super) fn start_with<
    W,
    P: Placement,
    Q: Placement,
    R: Placement,
    S: Placement,
    T: Placement,
    M: Placement,
    L: Placement,
    K: Placement,
    G: LineStores<1>,
    B: Placement,
>(
    cell: &ClaimCell<CoreControlRegisters<P, Q, R, S, T>, W>,
    permit: LaunchPermit<M, L, K, G, B>,
    entry: SecondaryEntry,
) -> Result<Hart1Grant<M, K, G>, CoresError> {
    let LaunchPermit {
        mut interrupts,
        mut wake_stub,
        mut monitor,
    } = permit;
    // (1) The ROM takes its boot-word path, not the light-sleep wake stub: after cause 5
    // or 6 of HP core 0 it jumps to bits 31:2 of LP_STORE8 when bit 0 (deep sleep) is
    // clear and the address is nonzero. No program of ours sleeps, and what an earlier
    // one left is not asked.
    //
    // SOURCE: ESP_IDF_4D80C1B2_S31_ROM_RTC_SLEEP_WAKE_STUB and
    // ROM_REV0_SECONDARY_WAKE_STUB in `soc/espressif/esp32s31/registers/evidence/lp-system.toml`.
    wake_stub.modify_lp_store8(|word| {
        word.set_lp_scratch8(0);
    });
    // (2) No source reaches the hart before its own start routes it.
    let routes = interrupts.bank();
    for source in 0..interrupt_core::route::COUNT {
        if let Ok(index) = Index::new(source) {
            routes.modify_route(index, |route| {
                route.set_map(interrupt_core::route::Map::Disconnected.into());
            });
        }
    }
    routes.order(Fence::All);
    // (3) Release, the boot word last. Between the hart's reset and its first instruction of
    // ours its recorder goes on, which that reset took down and nothing takes down again.
    operate(cell, |words| {
        driver::release(words, HART, entry.address(), STALL_POLLS, |_| {
            monitor.record(HART.hart());
        })
    })?
    .map_err(|Unconfirmed| CoresError::Unconfirmed)?;
    Ok(interrupts)
}

/// Clear the started hart's boot word over `cell`'s words.
pub(super) fn retire_with<
    W,
    P: Placement,
    Q: Placement,
    R: Placement,
    S: Placement,
    T: Placement,
>(
    cell: &ClaimCell<CoreControlRegisters<P, Q, R, S, T>, W>,
) -> Result<(), CoresError> {
    operate(cell, |words| driver::retire_boot_address(words, HART))
}

#[cfg(test)]
impl<'a>
    LaunchPermit<
        oer_portable_machine_mmio::Host<'a>,
        oer_portable_machine_mmio::Host<'a>,
        oer_portable_machine_mmio::Host<'a>,
        crate::system::platform::interrupt_controller::HostLines<'a, 1>,
        oer_portable_machine_mmio::Host<'a>,
    >
{
    /// The permit over host memory: hart 1's route bank, LP_SYS,
    /// hart 1's CLIC, its pending bytes and the bus monitor (their own memory: a host block
    /// borrows its memory alone).
    pub(super) fn host(
        routes: &'a mut [u32],
        lp_sys: &'a mut [u32],
        clic: &'a mut [u32],
        pending: &'a mut [u32],
        enables: &'a mut [u32],
        monitor: &'a mut [u32],
    ) -> Result<Self, oer_portable_machine_mmio::HostTooSmall> {
        let (lines, config) = oer_soc_espressif_esp32s31_pac::clic::clic_host(clic)?;
        Ok(Self {
            interrupts: InterruptGrant::new(
                Hart1Routes::new(interrupt_core::InterruptCore1::host(routes)?),
                lines,
                Some(config),
                crate::system::platform::interrupt_controller::HostLines::host(pending, enables)?,
            ),
            wake_stub: LpWakeStub::host(lp_sys)?,
            monitor: BusMonitor::new(
                oer_soc_espressif_esp32s31_pac::bus_monitor::BusMonitorHarts::host(monitor)?,
            ),
        })
    }
}
