//! What the MAC's block is, as the type of its one owner: what a receive ring
//! is published over and released over.
//!
//! | State | What its block is | What it becomes |
//! |---|---|---|
//! | [`Off`] | its clocks off, or about to go | [`Unreset`], by the proof of its clocks |
//! | [`Unreset`] | clocked, not reset since | [`AtReset`], by its first reset; let go, [`Off`] |
//! | [`AtReset`] | at its reset | [`Starting`], its walker off; let go, [`Off`] |
//! | [`Starting`] | asked to start | [`Ready`], by a look at its answer; given up, [`Halted`] |
//! | [`Ready`] | ready, not configured | [`Prepared`], by its configuration |
//! | [`Prepared`] | configured, its walker off, its core held | [`Open`]; given up, [`Halted`] |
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

use oer_portable_machine_mmio::{
    At, Instance, Placement, ResetBy, ResetLine, Shut, StandsByStates, StandsOn,
};
use oer_portable_time_contracts_settle::{Settle, SettleCounter, SettleLimit, hold, settle};

use crate::mac::ColdStart;
use crate::receive::{ReceiveWalker, WalkerEdge};
use crate::registers::{
    self, clocks, dictionaries::Interface, resets, rx_csi_control::RxUnitsPerInterrupt,
};
use crate::transmit::{Sends, Silent};
use crate::{ColdPriorities, DelaySlot, MAC_STOP_HOLD, Mac, MacActivity, MacAddress, TxPowerTable};

/// A MAC whose clocks are off, or are let go: nothing of it is read or written, for behind a closed
/// clock a write is lost and says nothing of it.
///
/// It offers no operation:
///
/// ```compile_fail,E0599
/// use oer_ip_espressif_wifi_mac_block::Off;
/// use oer_portable_machine_mmio::Placement;
/// fn asked<P: Placement>(mac: &Off<P>) -> bool {
///     mac.activity().is_idle()
/// }
/// ```
///
/// and becomes one that does by the proof of both its clocks alone:
///
/// ```compile_fail,E0277
/// use oer_ip_espressif_wifi_mac_block::{Off, Unreset};
/// use oer_portable_machine_mmio::Placement;
/// fn unproven<P: Placement>(mac: Off<P>) -> Unreset<P> {
///     mac.clocked(&())
/// }
/// ```
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct Off<P: Placement> {
    words: Shut<registers::MacWords<P>, clocks::Bus>,
    second_interrupt_events: Shut<registers::SecondInterruptEvents<P>, clocks::Bus>,
    /// Its handler has these too, whose line is open while a run is.
    interrupt_events: registers::InterruptEvents<P>,
}

/// A MAC whose block was not reset since its clocks came on.
#[must_use = "dropping a register owner permanently loses its register authority"]
pub struct Unreset<P: Placement>(Mac<P>);

/// A MAC at its reset: the pulse was made with its clocks on.
///
/// What the pulse leaves: no queue has a chain, no key entry is valid, no receive agreement stands,
/// the core's gates are closed. What it leaves switched on: the receive walker's enable, with BASE at
/// a value of no storage's (`HW_WIFIMAC_RESET_RING_MEMORY_UNTOUCHED_20261223`); so what makes the
/// block's next use safe clears it first, the ring's release and [`Self::start`].
///
/// It is the proof of the reset, by a borrow, and it serves one preparation:
///
/// ```compile_fail,E0382
/// use oer_ip_espressif_wifi_mac_block::{AtReset, Starting, receive::ReceiveWalker};
/// use oer_portable_machine_mmio::Placement;
/// fn twice<P: Placement>(mac: AtReset<P>, walker: &mut ReceiveWalker<P>) -> [Starting<P>; 2] {
///     [mac.start(walker), mac.start(walker)]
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

/// A MAC that was asked to start: its walker is off, and its core closed.
///
/// Nothing of it is configured before it answered:
///
/// ```compile_fail,E0599
/// use oer_ip_espressif_wifi_mac_block::{Addresses, Beside, Prepared, Starting, receive::ReceiveWalker};
/// use oer_ip_espressif_wifi_mac_block::RxUnitsPerInterrupt;
/// use oer_portable_machine_mmio::Placement;
/// fn unanswered<P: Placement, B: Beside<P>>(
///     mac: Starting<P>, walker: &mut ReceiveWalker<P>, beside: &mut B, addresses: Addresses,
///     units: RxUnitsPerInterrupt,
/// ) -> Prepared<P> {
///     mac.configure(walker, beside, addresses, units)
/// }
/// ```
#[must_use = "a MAC that was asked to start goes on, or home by its block's reset"]
pub struct Starting<P: Placement>(Mac<P>);

/// A MAC ready to be configured, its walker off and its core closed.
#[must_use = "a MAC that was asked to start goes on, or home by its block's reset"]
pub struct Ready<P: Placement>(Mac<P>);

/// A MAC that is configured, its walker off and its core held: nothing of it runs.
#[must_use = "a MAC that was asked to start goes on, or home by its block's reset"]
pub struct Prepared<P: Placement>(Mac<P>);

/// What a MAC that was asked to start answers to one look.
#[must_use = "a MAC that was asked to start goes on, or home by its block's reset"]
pub enum Look<P: Placement> {
    /// It is ready to be configured.
    Ready(Ready<P>),
    /// Not yet: it is looked at again, or given up.
    Pending(Starting<P>),
}

/// The receive addresses that a configuration publishes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Addresses {
    /// The station's.
    pub station: MacAddress,
    /// The access point's.
    pub access_point: MacAddress,
}

/// A MAC shows the clock of its own register bus: there is a [`Mac`] with its clocks on alone ([`Off::clocked`]), and
/// what its chip said of the proof that opened it holds of the MAC's states.
impl<I: Instance> StandsOn<clocks::Bus, Mac<At<I>>> for At<I> {}
impl<I: Instance> StandsByStates<clocks::Bus, Mac<At<I>>> for At<I> {}

/// A placement whose MAC shows the clock of its register bus. The receive
/// walker's registers lie behind it too, and no state of the MAC has them: a preparation is lent them, and a published
/// ring has them by value from its publication over an open MAC to its release over that MAC at its reset.
pub trait ShowsItsBus: Sized + StandsByStates<clocks::Bus, Mac<Self>> {}
impl<P: StandsByStates<clocks::Bus, Mac<P>>> ShowsItsBus for P {}

/// What a configuration asks of what lies beside the MAC, each answered where it stands in the
/// vendor's order: an answer of the platform, and two writes of other blocks' words, which this
/// unit does not name.
pub trait Beside<P: Placement> {
    /// The coexistence's priorities, which the vendor asks of its system: entries of a table that
    /// no code changes.
    const PRIORITIES: ColdPriorities;

    /// The slot of the MAC's delay, by a random number: the vendor has it of its system's `_random`,
    /// in the on-chip branch of `hal_he_set_mac_delay`.
    fn delay(&mut self) -> DelaySlot;
    /// The baseband takes no low rate: `phy_disable_low_rate`, which `hal_mac_disable_low_rate`
    /// calls. `mac` shows the clock that the MAC's register bus shares with the baseband's.
    fn low_rate_off(&mut self, mac: &Mac<P>);
    /// The MAC's timer follows the slow clock: `hal_timer_update_by_rtc`. `mac` shows that the MAC's clocks are on.
    fn follow_slow_clock(&mut self, mac: &Mac<P>);
}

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
/// - of a start that did not end in a run, by [`Starting::give_up`] or [`Prepared::give_up`]: since its last reset its core was
///   never opened, its walker was switched off before it was asked anything, and no ring was
///   published. So there is nothing to stop, and the reset ends its request.
#[must_use = "a halted MAC's block is reset"]
pub struct Halted<P: Placement>(Mac<P>);

/// How long the MAC's activity is read for the MAC to go idle, after the
/// request's own hold: several times the longest seen.
const MAC_IDLE_WAIT: SettleLimit = SettleLimit::constant::<20>();

/// The wait after the MAC read idle.
///
/// SOURCE(esp32s31): complete pinned `libpp.a[hal_mac.o]::hal_mac_deinit`, its last wait.
const MAC_IDLE_HOLD: SettleLimit = SettleLimit::constant::<5>();

/// The MAC did not go idle after its stop request: its request stands, and
/// only a stop, whose end is the block's reset, leaves it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacBusy {
    /// The activity read last.
    pub activity: MacActivity,
}

/// The pulse of the block's reset, its clocks on.
fn pulse(line: &impl ResetLine<resets::Mac>) {
    line.assert();
    line.release();
}

impl<P: Placement> Off<P> {
    /// The MAC of its words, as a chip has them of its registers, of which nothing is known.
    pub const fn of(
        words: Shut<registers::MacWords<P>, clocks::Bus>,
        interrupt_events: registers::InterruptEvents<P>,
        second_interrupt_events: Shut<registers::SecondInterruptEvents<P>, clocks::Bus>,
    ) -> Self {
        Self {
            words,
            second_interrupt_events,
            interrupt_events,
        }
    }

    /// The MAC with its clocks on, as `clocks` shows. Nothing is written.
    ///
    /// The states behind it are values and hold no borrow of `clocks`. Who switches them on keeps them on until the MAC
    /// is off again ([`Unreset::off`], [`AtReset::off`]), and says so where it says of `C` that it is the proof
    /// (`StandsByStates`).
    pub fn clocked<C>(self, clocks: &C) -> Unreset<P>
    where
        P: StandsOn<clocks::Mac, C> + StandsByStates<clocks::Bus, C>,
    {
        let Self {
            words,
            second_interrupt_events,
            interrupt_events,
        } = self;
        Unreset(Mac::of(
            words.by_states(clocks),
            interrupt_events,
            second_interrupt_events.by_states(clocks),
        ))
    }

    /// `mac` taken as at rest, for a run over a journal: nothing is written for it.
    #[cfg(any(test, feature = "test-support"))]
    pub fn of_modelled(mac: Mac<P>) -> Self {
        Self::at_rest(mac)
    }

    /// `mac` at rest.
    fn at_rest(mac: Mac<P>) -> Self {
        let Mac {
            words,
            interrupt_events,
            second_interrupt_events,
        } = mac;
        Self::of(
            Shut::new(words),
            interrupt_events,
            Shut::new(second_interrupt_events),
        )
    }
}

impl<P: Placement> Unreset<P> {
    /// The MAC let go as its clocks left it, before they go off.
    pub fn off(self) -> Off<P> {
        Off::at_rest(self.0)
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
    /// The MAC asked to start, `walker` its receive walker, whose enable is cleared and ordered
    /// first: the block's reset sets it, with BASE at a value of no storage's
    /// (`HW_WIFIMAC_RESET_SETS_WALKER_ENABLE_20261116`), and nothing of the MAC is asked before the
    /// walker is off. The vendor clears it right after the reset and again in `mac_txrx_init`'s
    /// suffix, and so does [`Ready::configure`] again.
    pub fn start(self, walker: &mut ReceiveWalker<P>) -> Starting<P>
    where
        P: ShowsItsBus,
    {
        let Self(mut mac) = self;
        walker.opened(&mac).edge();
        mac.request_cold_start();
        Starting(mac)
    }

    /// The MAC let go as its reset left it, to be reset first when its clocks come on again.
    pub fn off(self) -> Off<P> {
        Off::at_rest(self.0)
    }
}

impl<P: Placement> Starting<P> {
    /// The ready edge, looked at once. How often and how long is its caller's.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp[hal_mac.o]::hal_init`, offsets `0x00..0x3a`; the
    /// vendor waits forever for the edge. Its interrupt cleanup after it (mask and clear every MAC
    /// event) is the run's, which clears both banks as it opens them.
    pub fn look(self) -> Look<P> {
        let Self(mac) = self;
        match mac.cold_start() {
            ColdStart::Ready => Look::Ready(Ready(mac)),
            ColdStart::Pending => Look::Pending(Self(mac)),
        }
    }

    /// Give it up: nothing is written, since nothing of it runs ([`Halted`]).
    pub fn give_up(self) -> Halted<P> {
        Halted(self.0)
    }
}

impl<P: Placement> Ready<P> {
    /// The role-neutral configuration of the MAC, one stretch without a wait: `walker` is its
    /// receive walker, lent for its enable and its control word, `beside` what of it is not the
    /// MAC's, and `units` how many of one PPDU it receives for one interrupt.
    ///
    /// The order is the vendor's: the complete pinned `libpp.a[hal_mac.o]::hal_init`,
    /// `mac_txrx_init` and `mac_last_rxbuf_init`. It stops before a descriptor base is published,
    /// which is the ring's cold publication's, and leaves the core held: its opening is
    /// [`Prepared::open`]'s. The interrupt banks stay closed until the run opens them.
    pub fn configure<B: Beside<P>>(
        self,
        walker: &mut ReceiveWalker<P>,
        beside: &mut B,
        addresses: Addresses,
        units: RxUnitsPerInterrupt,
    ) -> Prepared<P>
    where
        P: ShowsItsBus,
    {
        let Self(mut mac) = self;
        // The handshake is complete, but no receive addresses or ring exist yet.
        // Keep the core held throughout configuration and the first BASE write.
        mac.hold();

        // Direct prefix, all three exact on-chip HE callback paths, then suffix.
        mac.init_txrx_prefix();
        mac.init_txrx_callbacks(beside.delay());
        mac.init_txrx_suffix();
        walker.opened(&mac).clear_enable();

        // Complete four-queue direct/leaf transaction from `hal_init`.
        mac.init_receive_policies();

        // `mac_rxbuf_init`'s prefix is the receive ring's cold publication's,
        // before its one BASE (`RxRing::publish_cold`).

        mac.init_he_prefix();
        // The vendor's `hal_init_tx_pwr` stands here, and again behind its tuned channel. The powers
        // are a channel's, so ours are written once, behind the first one and before the core opens
        // ([`Prepared::open`]); until then nothing of the MAC answers. The vendor's
        // dbg_read_tx_power follows (`BLOB_LIBPP_DBG_READ_TX_POWER`): 25 more queries of the PHY,
        // their answers dropped. Its ROM reasserts fields of the PHY's that our PHY's initialization
        // owns; ours would compute and drop, so it is not made.
        mac.init_he_suffix();

        // Complete `mac_last_rxbuf_init`, including its three separate enable RMWs.
        mac.init_last_rx_buffer();

        beside.low_rate_off(&mac);
        // REDUNDANT: the baseband's hang time again: the three callbacks above
        // wrote this value, and nothing between changes it. SOURCE(esp32s31): the pinned
        // `libpp.a`, whose `hal_mac_disable_low_rate` ends in
        // `hal_he_set_bbrxhung_time(0)`; the pair `mac-start`. Not known: an
        // effect of the write beyond its value. So it stays.
        mac.set_bb_rx_hang_time();

        // `hal_crypto_init`: even unencrypted promiscuous frames traverse the
        // common RX crypto bypass block.
        mac.initialize_crypto_bypass();

        // Complete `hal_attenna_init`: 34 RMW edges, including both reverse
        // traversals of the eight queue/vector-bank words.
        mac.init_antenna();

        // Complete direct hal_init tail before its first COEX operation.
        mac.init_tail(units);
        walker.opened(&mac).enable_hw_beacon_reload();
        beside.follow_slow_clock(&mac);

        // Complete seventeen-edge COEX/PTI tail.
        mac.init_priorities(B::PRIORITIES);

        // The IRQ suffix of `hal_enable_mac`, the bank's enable, is the run's
        // (`Mac::open_interrupts`); the core-enable edge is the opening's.

        // Complete `wifi_set_rx_policy(0)`, which the vendor calls after
        // `hal_init` and before it enables the walker: both interface addresses,
        // each made valid by its publication, then both contexts closed. With both
        // contexts open and no rule set, the MAC took each frame to either address
        // as its own and acknowledged none
        // (`HW_WIFIMAC_ADDRESS_WITHOUT_A_RULE_20261224`); with both closed it took
        // none. The owner of an interface's rule makes its address valid again.
        mac.publish_address(Interface::Station, addresses.station);
        mac.publish_address(Interface::AccessPoint, addresses.access_point);
        mac.disable_receive_policies();

        Prepared(mac)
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
    /// Ask the MAC to stop and wait until it is idle: the request, the
    /// vendor's 20 µs, the activity read until idle, the vendor's 5 µs. The
    /// walker, the ring and the interrupt banks stay as they are, as the
    /// vendor leaves them. The request stays until [`Mac::release_stop_without_power_save`] or a stop.
    ///
    /// The request cuts a chain on the air (`HW_WIFIMAC_STOP_CUTS_TX_20261118`):
    /// that there is none is the caller's proof.
    ///
    /// It spins for at most 45 µs (20, 20 and 5) and masks nothing. SOURCE(esp32s31):
    /// the activity reads idle 0.5 to 3 µs after the request
    /// (`HW_WIFIMAC_STOP_THEN_WALKER_EDGE_20261119`), or as the first 20 µs
    /// end (`HW_WIFIMAC_STOP_WALKER_FIRST_20261119`); the vendor polls with
    /// no bound.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp[hal_mac.o]::hal_mac_deinit`
    /// (`BLOB_LIBPP_MAC_CHANNEL_SWITCH`).
    ///
    /// # Errors
    ///
    /// [`MacBusy`]: the MAC did not go idle, which the hardware must not do.
    pub fn quiet<K: SettleCounter + ?Sized>(&mut self, counter: &K) -> Result<(), MacBusy> {
        self.0.request_stop_without_power_save();
        hold(Settle::new(MAC_STOP_HOLD, counter));
        let mut last = self.0.activity();
        if !last.is_idle() {
            settle(Settle::new(MAC_IDLE_WAIT, counter), || {
                last = self.0.activity();
                last.is_idle().then_some(())
            })
            .map_err(|_| MacBusy { activity: last })?;
        }
        hold(Settle::new(MAC_IDLE_HOLD, counter));
        Ok(())
    }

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
    Open<Q>, |mac| Self(mac, PhantomData);
    Halted, |mac| Self(mac);
}

#[cfg(test)]
impl<P: Placement> Prepared<P> {
    /// `mac` taken as prepared, for a run over a journal: nothing is written for it.
    const fn of_modelled(mac: Mac<P>) -> Self {
        Self(mac)
    }
}

/// Lend `run` the unit's open MAC, as `_instance`, over a test's hook: for a procedure that is the unit's
/// alone.
#[cfg(any(test, feature = "test-support"))]
pub fn with_open<
    'a,
    I: oer_portable_machine_mmio::Instance,
    H: oer_portable_machine_mmio::hook::Hook,
    R,
>(
    hook: &'a H,
    _instance: I,
    run: impl FnOnce(&mut Open<oer_portable_machine_mmio::hook::Hooked<'a, H, I>>) -> R,
) -> R {
    run(&mut Open::of_modelled(Mac::hooked(hook)))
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
