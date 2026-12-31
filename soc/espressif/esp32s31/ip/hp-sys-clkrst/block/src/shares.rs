//! Who runs from the clock tree, by name.
//!
//! A [`Share`] is one holder's right to run from one node of the tree. [`BootClocks`]
//! gives them all at once ([`BootClocks::share_out`]), of the proof that the last node of them is
//! open, and is the [`Trunk`] from then on:
//! there is one of each, neither `Copy` nor `Clone`, and no other code makes one. So who
//! changes a node takes its shares back by value, and holding them proves that nobody runs
//! from it: [`Trunk::rejoin`] has all five, and gives [`BootClocks`] back.
//!
//! ```compile_fail,E0382
//! use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::Shares;
//! fn takes<T>(_: T) {}
//! fn twice(shares: Shares) {
//!     takes(shares.console);
//!     takes(shares.console);
//! }
//! ```
//! ```compile_fail,E0308
//! use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{Share, Shares, holder, node};
//! fn radio(_: Share<node::Reference160, holder::Radio>) {}
//! fn on_the_loop_s(shares: Shares) {
//!     radio(shares.voltage);
//! }
//! ```
//! Nobody shares a tree out whose nodes were not opened:
//!
//! ```compile_fail,E0061
//! use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::BootClocks;
//! fn too_soon(clocks: BootClocks) {
//!     let _shares = clocks.share_out();
//! }
//! ```
//! ```compile_fail,E0423
//! use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::Reference160Open;
//! let forged = Reference160Open(());
//! ```
//! ```compile_fail,E0423
//! use core::marker::PhantomData;
//! use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{Share, holder, node};
//! let forged: Share<node::BasebandPll, holder::Console> = Share(PhantomData);
//! ```

use core::marker::PhantomData;
use oer_soc_espressif_esp32s31_pac::dictionaries::ClockGate;

use oer_portable_machine_mmio::Placement;
use oer_soc_espressif_esp32s31_pac::hp_sys_clkrst::HpSysClkrstBootClock;

use crate::{BootClocks, Placed};

/// The nodes that somebody runs from.
///
/// SOURCE: ESP-IDF b30ad8ba `soc/esp32s31/include/soc/clk_tree_defs.h` (the PLLs and what
/// each feeds) and `components/esp_hal_clock/esp32s31/include/hal/clk_gate_ll.h` (both
/// references come from the BBPLL).
pub mod node {
    /// The 480 MHz PLL: `BBPLL`.
    pub enum BasebandPll {}
    /// The 160 MHz reference, a third of it: `PLL_F160M` of the register model.
    pub enum Reference160 {}
    /// The 240 MHz reference, half of it: `PLL_F240M`.
    pub enum Reference240 {}
}

/// Who runs from them.
pub mod holder {
    /// The flash, once its clock is tuned.
    pub enum Flash {}
    /// The USB Serial/JTAG console.
    pub enum Console {}
    pub enum Radio {}
    /// The loop that drives the regulators.
    pub enum Voltage {}
    /// The crypto blocks.
    pub enum Crypto {}
}

/// The right of `H` to run from the node `N`, which is on.
#[must_use = "a share let go does not come back, and its node changes no more"]
pub struct Share<N, H>(PhantomData<fn() -> (N, H)>);

impl<N, H> Share<N, H> {
    const fn new() -> Self {
        Self(PhantomData)
    }
}

/// Every share there is.
///
/// SOURCE: as [`node`]; ESP-IDF b30ad8ba
/// `components/esp_hw_support/port/esp32s31/esp_clk_tree.c` (`esp_clk_tree_initialize`: the
/// console and the loop each hold the BBPLL).
pub struct Shares {
    pub flash: Share<node::BasebandPll, holder::Flash>,
    pub console: Share<node::BasebandPll, holder::Console>,
    pub radio: Share<node::Reference160, holder::Radio>,
    pub voltage: Share<node::Reference160, holder::Voltage>,
    pub crypto: Share<node::Reference240, holder::Crypto>,
}

/// The clock tree's words once its shares are out: somebody runs from it.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct Trunk<P: Placement = Placed> {
    clocks: BootClocks<P>,
}

/// The gate of the 160 MHz reference is open, and is closed by nobody: the last write of who
/// holds the 480 MHz PLL on ([`BootClocks::open_reference_160m`]).
#[must_use = "the shares are given out by it"]
pub struct Reference160Open(pub(crate) ());

impl<P: Placement> BootClocks<P> {
    /// Give every share out, the nodes that they are of being on. Writes nothing.
    pub fn share_out(self, _last: Reference160Open) -> (Trunk<P>, Shares) {
        Trunk::of(self)
    }
}

impl<P: Placement> Trunk<P> {
    /// The trunk and the shares of a tree that another image of this start switched on: `words`
    /// as the root of the program has them, which no device was made of. Writes nothing and reads
    /// nothing back.
    ///
    /// Who has the words has every word of the tree: the root alone, and a test.
    pub fn handed_over(words: HpSysClkrstBootClock<P>) -> (Self, Shares) {
        Self::of(BootClocks::new(words))
    }

    fn of(clocks: BootClocks<P>) -> (Self, Shares) {
        (
            Self { clocks },
            Shares {
                flash: Share::new(),
                console: Share::new(),
                radio: Share::new(),
                voltage: Share::new(),
                crypto: Share::new(),
            },
        )
    }
}

/// The 160 MHz reference with its gate shut, and the shares of who ran from it.
#[must_use = "it opens the gate again"]
pub struct Reference160Shut {
    radio: Share<node::Reference160, holder::Radio>,
    voltage: Share<node::Reference160, holder::Voltage>,
}

impl<P: Placement> Trunk<P> {
    /// Shut the gate of the 160 MHz reference: its two holders gave their shares back, so nobody
    /// runs from it. The 480 MHz PLL behind it runs on, and the console with it, which has its
    /// share of that PLL and none here (HW_S31_REFERENCES_SHUT_ALONE_20261231).
    pub fn shut_reference_160m(
        &mut self,
        radio: Share<node::Reference160, holder::Radio>,
        voltage: Share<node::Reference160, holder::Voltage>,
    ) -> Reference160Shut {
        self.clocks.gate_reference_160m(ClockGate::Disabled);
        Reference160Shut { radio, voltage }
    }

    /// Open it again: both have their shares.
    pub fn open_reference_160m(
        &mut self,
        shut: Reference160Shut,
    ) -> (
        Share<node::Reference160, holder::Radio>,
        Share<node::Reference160, holder::Voltage>,
    ) {
        self.clocks.gate_reference_160m(ClockGate::Enabled);
        (shut.radio, shut.voltage)
    }

    /// The tree again as nobody runs from it: every share is back, which is the proof. The gate of the
    /// 160 MHz reference is shut, as who switches the 480 MHz PLL off wants it; who holds that PLL on
    /// opens it again and has the next proof ([`BootClocks::open_reference_160m`]).
    ///
    /// ```compile_fail,E0382
    /// use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{Shares, Trunk};
    /// fn with_the_console_on(trunk: Trunk, shares: Shares) {
    ///     let _console = shares.console;
    ///     let _clocks = trunk.rejoin(shares);
    /// }
    /// ```
    pub fn rejoin(self, shares: Shares) -> BootClocks<P> {
        let Shares {
            flash: Share(_),
            console: Share(_),
            radio: Share(_),
            voltage: Share(_),
            crypto: Share(_),
        } = shares;
        let mut clocks = self.clocks;
        clocks.gate_reference_160m(ClockGate::Disabled);
        clocks
    }

    /// The words, for the set-up of what nobody runs from yet: the memory PLL.
    pub const fn clocks(&mut self) -> &mut BootClocks<P> {
        &mut self.clocks
    }

    /// The gate of the 160 MHz reference as it stands, for a diagnostic record. Writes nothing.
    pub fn observe_reference_160m(&self) -> ClockGate {
        self.clocks.part.read_ref_160m_ctrl0().reg_ref_160m_clk_en()
    }
}
