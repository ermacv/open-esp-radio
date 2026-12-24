//! The clock tree's boot devices as the root hands them to the
//! bootstrap, which lends each to the driver that uses it.

use oer_portable_machine_mmio::{At, Placement};
use oer_soc_espressif_esp32s31_ip_hp_alive_sys_block::PllGates;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::BootClocks;
use oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::{CpllDivider, MemoryPllDivider};
use oer_soc_espressif_esp32s31_ip_pmu_block::BootPower;
use oer_soc_espressif_esp32s31_pac::instances;

/// The clock tree's boot devices, which the bootstrap lends to the CPU
/// clock's, the PSRAM's and the flash's drivers one by one.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct BootClockTree<
    P: Placement = At<instances::HpSysClkrst>,
    Q: Placement = At<instances::LpAonClkrst>,
    R: Placement = At<instances::HpAliveSys>,
    S: Placement = At<instances::Pmu>,
> {
    /// The keeper's boot clock words, the flash controllers' reset among
    /// them.
    pub clocks: BootClocks<P>,
    /// The CPU PLL's divider pair.
    pub divider: CpllDivider<Q>,
    /// The memory PLL's feedback divider.
    pub memory_divider: MemoryPllDivider<Q>,
    /// The PLLs' clock gates.
    pub gates: PllGates<R>,
    /// The PLLs' immediate ties and the PSRAM supply.
    pub power: BootPower<S>,
}
