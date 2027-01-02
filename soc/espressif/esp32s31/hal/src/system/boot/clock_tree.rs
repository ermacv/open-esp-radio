//! The clock tree's boot devices as the root hands them to the
//! bootstrap, which lends each to the driver that uses it.

use super::CpuProfile;
use crate::system::radio_parts::RadioParts;
use oer_portable_machine_mmio::{At, On, Placement, Places};
use oer_portable_values_counter::Hertz;
use oer_soc_espressif_esp32s31_ip_hp_alive_sys_block::PllGates;
use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{
    BootClocks, ClockGate, Reference160Open, Reference160Shut, Share, Shares, Trunk, holder, node,
};
use oer_soc_espressif_esp32s31_ip_lp_aon_clkrst_block::{CpllDivider, MemoryPllDivider};
use oer_soc_espressif_esp32s31_ip_pmu_block::{ActivePower, BootPower, Plls};
use oer_soc_espressif_esp32s31_pac::instances;

/// The clock tree's boot devices, which the bootstrap lends to the CPU
/// clock's and the PSRAM's drivers one by one.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct BootClockTree<
    P: Placement = At<instances::HpSysClkrst>,
    Q: Placement = At<instances::LpAonClkrst>,
    R: Placement = At<instances::HpAliveSys>,
    S: Placement = At<instances::Pmu>,
> {
    /// The keeper's words: the harts' clock and the PLLs' calibration.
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

impl BootClockTree {
    /// Give every share out, by the proof that the last node of them is open. Writes nothing.
    pub fn share_out(self, last: Reference160Open) -> (SharedClockTree, Shares) {
        let Self {
            clocks,
            divider,
            memory_divider,
            gates,
            power,
        } = self;
        let (trunk, shares) = clocks.share_out(last);
        let tree = SharedClockTree {
            trunk,
            divider,
            memory_divider,
            gates,
            power,
        };
        (tree, shares)
    }
}

/// The clock tree's devices once its shares are out: [`BootClockTree`], whose keeper is the
/// trunk.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct SharedClockTree {
    pub trunk: Trunk,
    pub divider: CpllDivider,
    pub memory_divider: MemoryPllDivider,
    pub gates: PllGates,
    pub power: BootPower,
}

impl SharedClockTree {
    /// The tree of a program that gave its shares out anew. Writes nothing.
    pub const fn running(self) -> RunningClocks {
        RunningClocks { tree: self }
    }
}

/// The tree of a program while nobody runs from the 480 MHz PLL, with the word of the active state
/// that switches it ([`RunningClocks::rejoin`]).
pub struct RestingClocks<'a, P: Placement = At<instances::Pmu>> {
    pub tree: BootClockTree,
    /// The PLLs' power in the active state.
    pub active: ActivePower<Plls, On<'a, P>>,
}

/// The clock tree a program is entered with: its own bootstrap switched it on. It gives its
/// shares out ([`Self::running`]) and has no operation else.
#[must_use = "without the tree's shares nothing says that it runs from the tree"]
pub struct Clocks {
    tree: SharedClockTree,
    shares: Shares,
}

impl Clocks {
    /// The harts' rate: every image's bootstrap brings them to
    /// [`CpuProfile::DEFAULT`], or ends the start.
    pub const HARTS: Hertz = CpuProfile::DEFAULT.clock().rates.cpu;

    /// The tree over the root's words, as the bootstrap of the same image left it: the 480 MHz PLL
    /// on, and its shares not yet given.
    pub(crate) const fn handed_over(tree: SharedClockTree, shares: Shares) -> Self {
        Self { tree, shares }
    }

    /// The tree runs, and each of `Shares` is one holder's. Writes nothing and reads
    /// nothing back.
    pub fn running(self) -> (RunningClocks, Shares) {
        let Self { tree, shares } = self;
        (RunningClocks { tree }, shares)
    }
}

/// The clock tree while somebody runs from it. It stays with the start.
pub struct RunningClocks {
    tree: SharedClockTree,
}

/// The words of the harts' clock and of the CPU PLL, all that move them, lent together.
pub struct HartsClock<'a, P: Placement = At<instances::Pmu>> {
    pub clocks: &'a mut BootClocks,
    pub divider: &'a mut CpllDivider,
    pub gates: &'a mut PllGates,
    pub power: &'a mut BootPower,
    /// The PLLs' power in the active state.
    pub active: ActivePower<Plls, On<'a, P>>,
}

impl RunningClocks {
    /// The harts' clock, which every code of the program runs from and which nobody holds a share of:
    /// the CPU clock's driver takes it down to the crystal and brings it back. It is lent for the radio's
    /// parts, so for as long as they are at rest: the PLLs' power lies in a word of theirs, and a
    /// radio that runs has them. A settle counted in cycles is longer meanwhile and never shorter
    /// ([`CycleCounter`](oer_soc_espressif_esp32s31_platform::cycles::CycleCounter)).
    ///
    /// ```compile_fail,E0061
    /// use oer_soc_espressif_esp32s31_hal::system::boot::RunningClocks;
    /// fn under_a_radio(clocks: &mut RunningClocks) {
    ///     let _harts = clocks.harts();
    /// }
    /// ```
    pub fn harts<'a, P: Places>(
        &'a mut self,
        radio: &'a mut RadioParts<P>,
    ) -> HartsClock<'a, P::At<instances::Pmu>> {
        let SharedClockTree {
            trunk,
            divider,
            memory_divider: _,
            gates,
            power,
        } = &mut self.tree;
        HartsClock {
            clocks: trunk.clocks(),
            divider,
            gates,
            power,
            active: radio.pll_power(),
        }
    }

    /// The tree again as nobody runs from the 480 MHz PLL ([`Trunk::rejoin`]): every share is back, and
    /// the radio's parts are at rest, as for [`Self::harts`]. The way back is
    /// [`BootClockTree::share_out`].
    pub fn rejoin<P: Places>(
        self,
        shares: Shares,
        radio: &mut RadioParts<P>,
    ) -> RestingClocks<'_, P::At<instances::Pmu>> {
        let SharedClockTree {
            trunk,
            divider,
            memory_divider,
            gates,
            power,
        } = self.tree;
        RestingClocks {
            tree: BootClockTree {
                clocks: trunk.rejoin(shares),
                divider,
                memory_divider,
                gates,
                power,
            },
            active: radio.pll_power(),
        }
    }

    /// [`Trunk::shut_reference_160m`].
    pub fn shut_reference_160m(
        &mut self,
        radio: Share<node::Reference160, holder::Radio>,
        voltage: Share<node::Reference160, holder::Voltage>,
    ) -> Reference160Shut {
        self.tree.trunk.shut_reference_160m(radio, voltage)
    }

    /// [`Trunk::open_reference_160m`].
    pub fn open_reference_160m(
        &mut self,
        shut: Reference160Shut,
    ) -> (
        Share<node::Reference160, holder::Radio>,
        Share<node::Reference160, holder::Voltage>,
    ) {
        self.tree.trunk.open_reference_160m(shut)
    }

    /// The gate of the 160 MHz reference as it stands, for a diagnostic record. Writes nothing.
    pub fn observe_reference_160m(&self) -> ClockGate {
        self.tree.trunk.observe_reference_160m()
    }
}
