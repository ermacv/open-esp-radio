//! What the MAC's block is, as the type of its one owner: what a receive ring
//! is published over and released over.
//!
//! | State | What its block is | What it becomes |
//! |---|---|---|
//! | [`Unreset`] | not reset since it was clocked | [`AtReset`], by its first reset |
//! | [`AtReset`] | at its reset | [`Prepared`], its walker off |
//! | [`Prepared`] | its walker off, asked to start or configured | [`Open`]; given up, [`Halted`] |
//! | [`Open`] | its core open | [`Halted`], by its halt |
//! | [`Halted`] | nothing of it runs | [`AtReset`], by its block's reset |
//!
//! There is one value of the MAC of a placement, moved from state to state. A reset takes it in the
//! one state it may be reset from, by the line that holds this block ([`ResetBy`]), so [`AtReset`]
//! is a pulse that was made. A state lends its MAC for the operations a chip's own code makes; none
//! but a MAC that nothing was built over gives it out.

use core::{
    marker::PhantomData,
    ops::{Deref, DerefMut},
};

use oer_portable_machine_mmio::{Placement, ResetBy, ResetLine};
use oer_portable_time_contracts_settle::{Settle, SettleCounter, hold};

use crate::receive::{ReceiveWalker, WalkerEdge};
use crate::registers::resets;
use crate::transmit::{Sends, Silent};
use crate::{MAC_STOP_HOLD, Mac, TxPowerTable};

/// A MAC whose block was not reset since its clocks came on, or whose clocks are off.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct Unreset<P: Placement>(Mac<P>);

/// A MAC at its reset: the pulse was made with its clocks on.
///
/// What the pulse leaves: no queue has a chain, no key entry is valid, no receive agreement stands,
/// the core's gates are closed. What it leaves switched on: the receive walker's enable, with BASE at
/// a value of no storage's (`HW_WIFIMAC_RESET_RING_MEMORY_UNTOUCHED_20261223`); so what makes the
/// block's next use safe clears it first, the ring's release and [`Self::prepared`].
///
/// It is the proof of the reset, by a borrow, and it serves one preparation:
///
/// ```compile_fail,E0382
/// use oer_ip_espressif_wifi_mac_block::{AtReset, Prepared, receive::ReceiveWalker};
/// use oer_portable_machine_mmio::Placement;
/// fn twice<P: Placement>(mac: AtReset<P>, walker: &mut ReceiveWalker<P>) -> [Prepared<P>; 2] {
///     [mac.prepared(walker), mac.prepared(walker)]
/// }
/// ```
///
/// Only a reset makes one:
///
/// ```compile_fail,E0423
/// use oer_ip_espressif_wifi_mac_block::{AtReset, Mac};
/// use oer_portable_machine_mmio::Placement;
/// fn made<P: Placement>(mac: Mac<P>) -> AtReset<P> {
///     AtReset(mac)
/// }
/// ```
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct AtReset<P: Placement>(Mac<P>);

/// A MAC on its way from its reset to its opening: its walker is off, and its core was not opened.
#[must_use = "a MAC that was asked to start goes on, or home by its block's reset"]
pub struct Prepared<P: Placement>(Mac<P>);

/// A MAC whose core is open: what a receive ring is published over.
///
/// It is not reset as it runs:
///
/// ```compile_fail,E0599
/// use oer_ip_espressif_wifi_mac_block::{AtReset, Open, registers::resets};
/// use oer_portable_machine_mmio::{Placement, ResetBy, ResetLine};
/// fn reset<P: ResetBy<resets::Mac, L>, L: ResetLine<resets::Mac>>(mac: Open<P>, line: &L) -> AtReset<P> {
///     mac.reset(line)
/// }
/// ```
#[must_use = "an open MAC ends by its halt and its block's reset"]
pub struct Open<P: Placement, Q = Sends>(Mac<P>, PhantomData<Q>);

/// A MAC on its way to its block's reset, nothing of it running. It is one of two:
///
/// - of a run, by [`Open::halt`]: its interrupt banks were closed and its stop request was made after
///   the walker's edge and held;
/// - of a start that did not end in a run, by [`Prepared::give_up`]: since its last reset its core was
///   never opened, its walker was switched off before it was asked anything, and no ring was
///   published. So there is nothing to stop, and the reset ends its request.
#[must_use = "a halted MAC's block is reset"]
pub struct Halted<P: Placement>(Mac<P>);

/// The pulse of the block's reset, its clocks on.
fn pulse(line: &impl ResetLine<resets::Mac>) {
    line.assert();
    line.release();
}

impl<P: Placement> Unreset<P> {
    /// `mac`, of which nothing is known.
    pub const fn of(mac: Mac<P>) -> Self {
        Self(mac)
    }

    /// The block's first reset since its clocks came on.
    pub fn first_reset<L: ResetLine<resets::Mac>>(self, line: &L) -> AtReset<P>
    where
        P: ResetBy<resets::Mac, L>,
    {
        pulse(line);
        AtReset(self.0)
    }
}

impl<P: Placement> AtReset<P> {
    /// The MAC to be prepared, `walker` its receive walker, whose enable is cleared and ordered: the
    /// block's reset sets it, with BASE at a value of no storage's
    /// (`HW_WIFIMAC_RESET_SETS_WALKER_ENABLE_20261116`), and nothing of the MAC is asked before the
    /// walker is off.
    pub fn prepared(self, walker: &mut ReceiveWalker<P>) -> Prepared<P> {
        walker.edge();
        Prepared(self.0)
    }

    /// The MAC let go as its reset left it, to be reset first when its clocks come on again.
    pub fn at_rest(self) -> Unreset<P> {
        Unreset(self.0)
    }
}

impl<P: Placement> Prepared<P> {
    /// Open the core, clocked, its runtime stop held, before the receive ring's cold publication
    /// writes BASE. From here the MAC is at rest again only through its halt and its block's reset.
    ///
    /// `powers` are the tuned channel's, written before the core opens: the MAC has them before it
    /// can answer anything by itself.
    pub fn open(self, powers: &TxPowerTable) -> Open<P> {
        let Self(mut mac) = self;
        mac.init_transmit_power(powers);
        mac.open_core();
        Open(mac, PhantomData)
    }

    /// Give it up: nothing is written, since nothing of it runs ([`Halted`]).
    pub fn give_up(self) -> Halted<P> {
        Halted(self.0)
    }
}

impl<P: Placement> Open<P> {
    /// The MAC of a port that sends nothing: the queues given up until its reset.
    pub fn silent(self) -> Open<P, Silent> {
        Open(self.0, PhantomData)
    }
}

impl<P: Placement, Q> Open<P, Q> {
    /// Halt the MAC after the walker's `edge`: both its interrupt banks closed and what stands in
    /// them cleared, what the walker raised last among it; then its stop asked and held on `counter`
    /// for [`MAC_STOP_HOLD`]. Nothing is read: a MAC that never goes idle is halted as a healthy
    /// one, and no activity decides the stop, whose end is the block's reset.
    ///
    /// The edge is of this MAC's walker, by its placement:
    ///
    /// ```compile_fail,E0308
    /// use oer_ip_espressif_wifi_mac_block::{Halted, Open, receive::WalkerEdge};
    /// use oer_portable_machine_mmio::Placement;
    /// use oer_portable_time_contracts_settle::SettleCounter;
    /// fn other<P: Placement, O: Placement, K: SettleCounter>(
    ///     mac: Open<P>,
    ///     edge: WalkerEdge<O>,
    ///     counter: &K,
    /// ) -> Halted<P> {
    ///     mac.halt(edge, counter)
    /// }
    /// ```
    pub fn halt<K: SettleCounter + ?Sized>(self, edge: WalkerEdge<P>, counter: &K) -> Halted<P> {
        let Self(mut mac, _) = self;
        mac.close_interrupts();
        let WalkerEdge { .. } = edge;
        mac.request_stop_without_power_save();
        hold(Settle::new(MAC_STOP_HOLD, counter));
        Halted(mac)
    }
}

impl<P: Placement> Halted<P> {
    /// The block's reset, which ends every stop. The reset, not the MAC's activity, proves that the
    /// hardware no longer writes.
    pub fn reset<L: ResetLine<resets::Mac>>(self, line: &L) -> AtReset<P>
    where
        P: ResetBy<resets::Mac, L>,
    {
        pulse(line);
        AtReset(self.0)
    }
}

/// A state lends its MAC. `of` makes it of one, for a run over a journal.
macro_rules! lends {
    ($($state:ident $(<$right:ident>)?, |$mac:ident| $of:expr;)*) => {
        $(
            impl<P: Placement $(, $right)?> Deref for $state<P $(, $right)?> {
                type Target = Mac<P>;
                fn deref(&self) -> &Mac<P> {
                    &self.0
                }
            }

            impl<P: Placement $(, $right)?> DerefMut for $state<P $(, $right)?> {
                fn deref_mut(&mut self) -> &mut Mac<P> {
                    &mut self.0
                }
            }

            #[cfg(any(test, feature = "test-support"))]
            impl<P: Placement> $state<P> {
                /// `mac` taken as in this state, for a run over a journal: nothing is written for it.
                pub const fn of_modelled($mac: Mac<P>) -> Self {
                    $of
                }

                /// Its MAC, for a run over a journal that takes it in another state.
                pub fn into_modelled(self) -> Mac<P> {
                    self.0
                }
            }
        )*
    };
}

lends! {
    Unreset, |mac| Self(mac);
    AtReset, |mac| Self(mac);
    Prepared, |mac| Self(mac);
    Open<Q>, |mac| Self(mac, PhantomData);
    Halted, |mac| Self(mac);
}

impl<P: Placement> Open<P> {
    /// Its MAC, for the queues that it lends.
    pub(crate) const fn mac(&mut self) -> &mut Mac<P> {
        &mut self.0
    }
}

impl<P: Placement> AtReset<P> {
    /// Its MAC, for the queues that it lends.
    pub(crate) const fn mac(&mut self) -> &mut Mac<P> {
        &mut self.0
    }
}

#[cfg(test)]
mod tests;
