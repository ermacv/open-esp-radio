//! Who runs from the clock tree, by name.
//!
//! A [`Share`] is one holder's right to run from one node of the tree. [`BootClocks`]
//! gives them all at once ([`BootClocks::share_out`]) and is the [`Trunk`] from then on:
//! there is one of each, neither `Copy` nor `Clone`, and no other code makes one. So who
//! changes a node takes its shares back by value, and holding them proves that nobody runs
//! from it.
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
//! ```compile_fail,E0423
//! use core::marker::PhantomData;
//! use oer_soc_espressif_esp32s31_ip_hp_sys_clkrst_block::{Share, holder, node};
//! let forged: Share<node::BasebandPll, holder::Console> = Share(PhantomData);
//! ```

use core::marker::PhantomData;

use oer_portable_machine_mmio::Placement;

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

impl<P: Placement> BootClocks<P> {
    /// Give every share out. Writes nothing.
    ///
    /// The caller has the 480 MHz PLL on and the 160 MHz reference open, for as long as a share of it is out: it wrote so,
    /// or it is a program whose bootstrap did.
    pub const fn share_out(self) -> (Trunk<P>, Shares) {
        (
            Trunk { clocks: self },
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

impl<P: Placement> Trunk<P> {
    /// The words, for the set-up of what nobody runs from yet: the memory PLL.
    pub const fn clocks(&mut self) -> &mut BootClocks<P> {
        &mut self.clocks
    }

    /// The word of the 160 MHz reference as it stands, for a diagnostic record. Writes nothing.
    pub fn observe_reference_160m(&self) -> u32 {
        self.clocks.part.read_ref_160m_ctrl0().record_word()
    }
}
