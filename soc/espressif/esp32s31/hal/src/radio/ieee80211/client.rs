//! Wi-Fi's level over the shared radio: its power and its clocks, as one
//! guard, and the MAC's part, whose type says what its block is.
//!
//! The concurrent split hands Wi-Fi its MAC partition, the enables of the MAC's two interrupt
//! banks among it (the root hands the first bank's events to its handler); the modem clocks and
//! every shared register stay with the radio's domain.
//!
//! [`WifiOff::on`] is the one way to have Wi-Fi on: its module's clocks
//! through the modem clock accounting, with which the modem's register bus is
//! open, then its power-up (its power gate, its low-power clock), for the
//! length of a body. The body is given the MAC's part and
//! gives it back at rest ([`MacAtRest`]), or it does not compile. Every way out
//! of it takes the level down: the power, then the clocks. Neither waits, and
//! neither can refuse.
//!
//! | Part | What its block is | What it offers |
//! |---|---|---|
//! | [`UnresetMac`] | clocked, not reset since | its first reset; to be given back |
//! | [`ResetMac`] | at its reset | the release of what an ended run built over it; one cold start; to be given back |
//! | [`StartingMac`] | asked to start | a look at its ready edge; to be given up |
//! | [`ReadyMac`] | ready, not configured | its configuration |
//! | [`PreparedMac`] | prepared, its walker off, its core held | the core's opening; to be given up |
//! | [`OpenMac`] | its core open | the ring's publication, the queues, the port's operations; its halt |
//! | [`HaltedMac`] | halted, or given up before its core opened | its reset, by [`WifiOn`] alone |
//!
//! There is one value of the MAC, moved from state to state: no state is told
//! by a token beside it. A reset ends every claim about the block and no right
//! to it, so it takes the MAC in the one state it may be reset from and gives
//! back [`ResetMac`]. What an ended run built over the block is released by a
//! borrow of that value: its type names the instance, and its being alive the
//! run, for the next preparation takes it.
//!
//! A MAC that was asked for anything comes back only through its block's reset: by its halt where
//! its core was opened, which closes both its interrupt banks, and as it stands where it was not. So
//! Wi-Fi's clocks close over no bank that is open and over no request that stands: a MAC at rest is as
//! its reset left it, or as it was clocked.
//!
//! The runtime MAC HAL needs no radio domain, because the Wi-Fi hot path
//! touches Wi-Fi registers only.

use core::mem::MaybeUninit;
use oer_ip_espressif_wifi_mac_block::{
    Open,
    transmit::{Sends, Silent, TxQueues},
};

use oer_ip_espressif_wifi_mac_block::{
    AtReset, Halted, Prepared, TxPowerTable, Unreset,
    receive::{RxRing, RxRingParts, Walker, WalkerEdge, WalkerEnabled, WalkerStart},
};
use oer_portable_memory_dma::arena::Brand;
use oer_portable_memory_placement::Occupied;

use crate::layouts::DmaWindow;
use crate::radio::ieee80211::registers::{
    Chip, MacPlacement, UnresetRegisters, WifiRxDmaRegisters,
};
use crate::radio::phy::{frequency::PhyChannelWidth, registers::RadioPlacement};
use crate::{
    radio::domain::RadioDomain,
    radio::ieee80211::mac::{MacBusy, WifiMacHal},
    system::owner::RadioAccess,
    system::root::WifiPartition,
};

/// What Wi-Fi's level stands on: the owner of the radio's domain while Wi-Fi
/// is on. The registered PHY's guard is one; a host test's is the domain
/// itself.
pub trait LendsRadio {
    /// The placement of the domain's registers.
    type Placement: RadioPlacement;
    /// Lend the radio's domain.
    fn radio(&mut self) -> &mut RadioDomain<Self::Placement>;
}

impl<P: RadioPlacement> LendsRadio for RadioDomain<P> {
    type Placement = P;
    fn radio(&mut self) -> &mut RadioDomain<P> {
        self
    }
}

/// Wi-Fi off: its MAC's registers, neither powered nor clocked.
///
/// Construction performs no MMIO.
#[must_use = "the Wi-Fi client retains its radio partition"]
pub struct WifiOff<M: MacPlacement = Chip> {
    mac: UnresetRegisters<M>,
}

impl WifiOff {
    /// Take the partition of a concurrent split: Wi-Fi, and the receive
    /// walker's registers by value, which the receive ring's parts hold
    /// (`RxRingParts`). This performs no MMIO.
    pub fn from_partition(partition: WifiPartition) -> (Self, WifiRxDmaRegisters) {
        let (mac, rx_dma) = partition.into_parts();
        (Self { mac }, rx_dma)
    }

    /// Return the partition, with the walker's registers. This performs no
    /// MMIO.
    pub fn into_partition(self, rx_dma: WifiRxDmaRegisters) -> WifiPartition {
        WifiPartition::from_parts(self.mac, rx_dma)
    }
}

impl<M: MacPlacement> WifiOff<M> {
    /// Wi-Fi on for the length of `body`, over the radio `over` lends, after
    /// the PHY's registration.
    ///
    /// Up: its module's clocks go on through the modem clock accounting, which
    /// switches on only what no other module holds and opens the modem's
    /// register bus at the first hold of anything; then its power gate opens
    /// and its low-power clock is selected. The baseband was reset at its
    /// clock's first hold.
    /// Down, at the body's end or at this future's: the low-power clock at its
    /// reset values, the power gate, the clocks last.
    ///
    /// The body is given the MAC, its block not reset since the clocks came
    /// on, and gives it back at rest. This future is pinned where it is made.
    ///
    /// It lies in the place of its task, which awaits it to its end: nothing
    /// drops an operation on hardware. Whoever wants the radio back asks for
    /// it (the session's `Release`), and the body returns.
    ///
    /// ```no_run
    /// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{LendsRadio, WifiOff};
    /// async fn powered<R: LendsRadio>(wifi: WifiOff, phy: &mut R) -> WifiOff {
    ///     let (wifi, ()) = wifi.on(phy, async |_on, mac| (mac.into(), ())).await;
    ///     wifi
    /// }
    /// ```
    ///
    /// There is no way out without the MAC:
    ///
    /// ```compile_fail,E0308
    /// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{LendsRadio, WifiOff};
    /// async fn powered<R: LendsRadio>(wifi: WifiOff, phy: &mut R) {
    ///     let _ = wifi.on(phy, async |_on, _mac| ()).await;
    /// }
    /// ```
    ///
    /// What Wi-Fi is on over does not end under it:
    ///
    /// ```compile_fail,E0505
    /// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{LendsRadio, WifiOff};
    /// async fn powered<R: LendsRadio>(wifi: WifiOff, mut phy: R) {
    ///     let on = wifi.on(&mut phy, async |_on, mac| (mac.into(), ()));
    ///     drop(phy);
    ///     let _ = on.await;
    /// }
    /// ```
    pub async fn on<R: LendsRadio, T>(
        self,
        over: &mut R,
        body: impl AsyncFnOnce(&mut WifiOn<'_, R>, UnresetMac<M>) -> (MacAtRest<M>, T),
    ) -> (Self, T) {
        let Self { mac } = self;
        let level = Level::up(over);
        let mac = UnresetMac {
            access: RadioAccess::from_clocked(mac),
        };
        let (MacAtRest { access }, out) = body(&mut WifiOn { over: level.over }, mac).await;
        (
            Self {
                mac: access.into_registers(),
            },
            out,
        )
    }
}

/// Wi-Fi's power and clocks: up while it lives.
struct Level<'r, R: LendsRadio> {
    over: &'r mut R,
}

impl<'r, R: LendsRadio> Level<'r, R> {
    /// The guard is made before the level's first write.
    fn up(over: &'r mut R) -> Self {
        let level = Self { over };
        level.over.radio().wifi_clocked().power_up();
        level
    }
}

impl<R: LendsRadio> Drop for Level<'_, R> {
    fn drop(&mut self) {
        // Held already: nothing is written before the power goes down.
        let mut clocked = self.over.radio().wifi_clocked();
        clocked.power_down();
        clocked.release();
    }
}

/// Wi-Fi on, as the body of [`WifiOff::on`] has it.
#[must_use = "Wi-Fi is on for the length of its body"]
pub struct WifiOn<'r, R: LendsRadio> {
    over: &'r mut R,
}

impl<R: LendsRadio> WifiOn<'_, R> {
    /// What Wi-Fi is on over: the registered PHY.
    pub fn over(&mut self) -> &mut R {
        self.over
    }

    /// The first reset of the MAC's block since its clocks came on, and the
    /// write-back of what the block's other owners keep in it, for a channel of
    /// `width`. A few writes and one read, with no wait and no failure.
    ///
    /// The pulse is `modem_clock_module_mac_reset(PERIPH_WIFI_MODULE)`'s,
    /// through `modem_syscon_ll_reset_wifimac`; the write-back is
    /// [`SharedRadioRegisters::write_back_wifi_mac_foreign_words`](crate::radio::modem::SharedRadioRegisters::write_back_wifi_mac_foreign_words).
    pub fn first_reset<M: MacPlacement>(
        &mut self,
        mac: UnresetMac<M>,
        width: PhyChannelWidth,
    ) -> ResetMac<M>
    where
        R: LendsRadio<Placement = M::Radio>,
    {
        let UnresetMac { access } = mac;
        ResetMac {
            access: access.bring(|mac| {
                self.over
                    .radio()
                    .reset_wifi_mac_block(width, |line| mac.first_reset(line))
            }),
        }
    }

    /// The reset that ends every stop, after the walker's edge and the MAC's
    /// stop request and its hold, which `halted` is: the same writes as
    /// [`Self::first_reset`]. The reset, not the MAC's activity, proves that the
    /// hardware no longer writes: the MAC at its reset is what the receive
    /// ring's release and the transmit half's retirement borrow.
    ///
    /// The keys of the run go with it ([`ResetMac::erase_keys`]).
    ///
    /// A running MAC is not reset:
    ///
    /// ```compile_fail,E0308
    /// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{LendsRadio, OpenMac, WifiOn};
    /// use oer_soc_espressif_esp32s31_hal::radio::phy::frequency::PhyChannelWidth;
    /// fn reset<R: LendsRadio>(on: &mut WifiOn<'_, R>, running: OpenMac) {
    ///     let _ = on.reset_halted(running, PhyChannelWidth::Mhz20);
    /// }
    /// ```
    pub fn reset_halted<M: MacPlacement>(
        &mut self,
        halted: HaltedMac<M>,
        width: PhyChannelWidth,
    ) -> ResetMac<M>
    where
        R: LendsRadio<Placement = M::Radio>,
    {
        let HaltedMac { access } = halted;
        let mut mac = ResetMac {
            access: access.bring(|mac| {
                self.over
                    .radio()
                    .reset_wifi_mac_block(width, |line| mac.reset(line))
            }),
        };
        mac.erase_keys();
        mac
    }
}

/// The MAC clocked, its block not reset since.
#[must_use = "Wi-Fi's body gives the MAC back at rest"]
pub struct UnresetMac<M: MacPlacement = Chip> {
    access: RadioAccess<M, Unreset<M::Mac>>,
}

/// The MAC at its reset: the pulse was made with its clocks on, and the
/// foreign words inside the block are written back.
///
/// What the pulse leaves: no queue has a chain, no key entry is valid, no
/// receive agreement stands, the core's gates are closed. What it leaves
/// switched on: the receive walker's enable, with BASE at a value of no
/// storage's (`HW_WIFIMAC_RESET_RING_MEMORY_UNTOUCHED_20261223`); so what makes
/// the block's next use safe clears it first, the ring's release and the
/// preparation.
///
/// It is the proof of the reset, by a borrow, and it serves one preparation:
///
/// ```compile_fail,E0382
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{MacAtRest, ResetMac};
/// fn twice(mac: ResetMac) -> (MacAtRest, MacAtRest) {
///     (mac.into(), mac.into())
/// }
/// ```
///
/// Only [`WifiOn`]'s resets make one:
///
/// ```compile_fail,E0451
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::ResetMac;
/// use oer_soc_espressif_esp32s31_hal::system::owner::RadioAccess;
/// fn made(access: RadioAccess) -> ResetMac {
///     ResetMac { access }
/// }
/// ```
///
/// It lends its registers to read alone, so that nothing of a MAC that was not
/// prepared is started:
///
/// ```compile_fail,E0599
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::ResetMac;
/// fn resumed(mut mac: ResetMac) {
///     mac.access().wifi_mac_hal();
/// }
/// ```
#[must_use = "Wi-Fi's body gives the MAC back at rest"]
pub struct ResetMac<M: MacPlacement = Chip> {
    pub(super) access: RadioAccess<M, AtReset<M::Mac>>,
}

impl<M: MacPlacement> ResetMac<M> {
    /// The MAC's registers, to read.
    pub const fn readings(&self) -> &RadioAccess<M, AtReset<M::Mac>> {
        &self.access
    }

    /// Erase the key table: the ten words of each of its 25 entries written
    /// zero. The block's reset makes every entry invalid and keeps its words,
    /// the key's among them (`HW_WIFIMAC_RESET_KEYS_INVALID_WORDS_KEPT_20261220`),
    /// so without it a run's keys lie in the MAC until others are written over
    /// them. Every stop does it; the first reset does not, for nothing was
    /// installed. The vendor's stop erases no key: ours departs from it by
    /// decision (`mac-stop`, `tools/vendor/run`).
    ///
    /// 250 words written whole, none of them read, in one stretch with no wait, on
    /// the level of the stop's reset: at most 83 us at 320 MHz, which is the time with
    /// a read before each write. No bit of an entry stays, those that no field names
    /// among them.
    pub fn erase_keys(&mut self) {
        self.access.registers.mac.erase_key_table();
    }

    /// Release `ring`, which was published over this MAC before its reset: its parts and its
    /// place, empty ([`RxRing::release`]).
    pub fn release_ring<
        'p,
        B: Brand<Window = DmaWindow>,
        const BYTES: usize,
        const N: usize,
        W: Walker<DmaWindow, Placement = M::Mac>,
    >(
        &self,
        ring: Occupied<'p, RxRing<B, BYTES, N, W>>,
    ) -> (
        RxRingParts<B, BYTES, N, W>,
        &'p mut MaybeUninit<RxRing<B, BYTES, N, W>>,
    ) {
        RxRing::release(ring, &self.access.registers.mac)
    }

    /// The queues, for the transmit half's retirement: its device settles the
    /// chains the reset ended.
    pub const fn retiring(&mut self) -> TxQueues<'_, M::Mac, DmaWindow> {
        self.access.registers.mac.retiring()
    }
}

/// The MAC prepared, its walker off and its core held: nothing of it runs.
///
/// Only a preparation makes one, and an opening takes it, so no core opens by
/// a preparation of an earlier run:
///
/// ```compile_fail,E0382
/// use oer_ip_espressif_wifi_mac_block::TxPowerTable;
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{OpenMac, PreparedMac};
/// fn twice(prepared: PreparedMac, powers: &TxPowerTable) -> (OpenMac, OpenMac) {
///     (prepared.open(powers), prepared.open(powers))
/// }
/// ```
///
/// ```compile_fail,E0451
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::PreparedMac;
/// use oer_soc_espressif_esp32s31_hal::system::owner::RadioAccess;
/// fn made(access: RadioAccess) -> PreparedMac {
///     PreparedMac { access }
/// }
/// ```
#[must_use = "a MAC that was asked to start goes on, or home by its block's reset"]
pub struct PreparedMac<M: MacPlacement = Chip> {
    pub(super) access: RadioAccess<M, Prepared<M::Mac>>,
}

/// The MAC asked to start, its walker off and its core closed.
///
/// It does not go to rest as it is, for its request stands:
///
/// ```compile_fail,E0277
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{MacAtRest, StartingMac};
/// fn rest(starting: StartingMac) -> MacAtRest {
///     starting.into()
/// }
/// ```
///
/// nor does a prepared one:
///
/// ```compile_fail,E0277
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{MacAtRest, PreparedMac};
/// fn rest(prepared: PreparedMac) -> MacAtRest {
///     prepared.into()
/// }
/// ```
#[must_use = "a MAC that was asked to start goes on, or home by its block's reset"]
pub struct StartingMac<M: MacPlacement = Chip> {
    pub(super) access: RadioAccess<M, Prepared<M::Mac>>,
}

/// The MAC ready to be configured, its walker off and its core closed.
#[must_use = "a MAC that was asked to start goes on, or home by its block's reset"]
pub struct ReadyMac<M: MacPlacement = Chip> {
    pub(super) access: RadioAccess<M, Prepared<M::Mac>>,
}

impl<M: MacPlacement> StartingMac<M> {
    /// Give it up: nothing is written, since nothing of it runs ([`HaltedMac`]).
    pub fn give_up(self) -> HaltedMac<M> {
        let Self { access } = self;
        HaltedMac {
            access: access.bring(Prepared::give_up),
        }
    }
}

impl<M: MacPlacement> PreparedMac<M> {
    /// Give it up: nothing is written, since nothing of it runs ([`HaltedMac`]).
    pub fn give_up(self) -> HaltedMac<M> {
        let Self { access } = self;
        HaltedMac {
            access: access.bring(Prepared::give_up),
        }
    }

    /// Open the core, clocked, its runtime stop held, before the receive
    /// ring's cold publication writes BASE. From here the MAC is at rest again
    /// only through its halt and its block's reset.
    ///
    /// `powers` are the tuned channel's, written before the core opens: the MAC has them before it
    /// can answer anything by itself.
    pub fn open(self, powers: &TxPowerTable) -> OpenMac<M> {
        let Self { access } = self;
        OpenMac::of(access.bring(|mac| mac.open(powers)))
    }
}

/// The registers of an open MAC, `Q` its right to the transmit queues.
pub type OpenAccess<M = Chip, Q = Sends> = RadioAccess<M, Open<<M as MacPlacement>::Mac, Q>>;

/// The MAC, its core open: what the ring is published over, and what a port's
/// run works with. It holds the right to the four transmit queues, `Q`, until
/// its halt.
#[must_use = "an open MAC ends by its halt and its block's reset"]
pub struct OpenMac<M: MacPlacement = Chip, Q = Sends> {
    access: RadioAccess<M, Open<M::Mac, Q>>,
}

impl<M: MacPlacement> OpenMac<M> {
    /// `access` as an open MAC, whose timers may run.
    const fn of(mut access: RadioAccess<M>) -> Self {
        access.registers.power.open_timers();
        Self { access }
    }

    /// The four transmit queues.
    pub const fn transmit(&mut self) -> TxQueues<'_, M::Mac, DmaWindow> {
        self.access.registers.mac.transmit()
    }

    /// The MAC of a port that sends nothing: the queues given up until its
    /// reset.
    pub fn without_transmit(self) -> OpenMac<M, Silent> {
        OpenMac {
            access: self.access.bring(Open::silent),
        }
    }
}

impl<M: MacPlacement, Q> OpenMac<M, Q> {
    /// The MAC's registers, to read.
    pub const fn readings(&self) -> &RadioAccess<M, Open<M::Mac, Q>> {
        &self.access
    }

    /// The MAC's registers, for the run's own operations: its keys, its
    /// agreements, its rules and its readings.
    pub const fn access(&mut self) -> &mut RadioAccess<M, Open<M::Mac, Q>> {
        &mut self.access
    }

    /// The MAC's transactions ([`RadioAccess::wifi_mac_hal`]).
    pub fn wifi_mac_hal(&mut self) -> WifiMacHal<'_, M, Q> {
        self.access.wifi_mac_hal()
    }

    /// Publish a receive ring of `parts` over this MAC, in its `place`
    /// ([`RxRing::publish_cold`]).
    pub fn publish_ring<
        'p,
        const LONGEST: usize,
        B: Brand<Window = DmaWindow>,
        const BYTES: usize,
        const N: usize,
        W: Walker<DmaWindow, Placement = M::Mac>,
    >(
        &mut self,
        place: &'p mut MaybeUninit<RxRing<B, BYTES, N, W>>,
        parts: RxRingParts<B, BYTES, N, W>,
    ) -> (Occupied<'p, RxRing<B, BYTES, N, W>>, WalkerStart<M::Mac>) {
        RxRing::publish_cold::<LONGEST>(place, parts, &mut self.access.registers.mac)
    }

    /// Release the MAC's receive with the walker started on a published ring:
    /// [`Self::resume`]'s writes.
    pub fn start_receive(&mut self, _walker: &WalkerEnabled<M::Mac>) {
        self.resume();
    }

    /// Ask the MAC to stop and wait until it is idle: the request, the
    /// vendor's 20 µs, the activity read until idle, the vendor's 5 µs. The
    /// walker, the ring and the interrupt banks stay as they are, as the
    /// vendor leaves them. The request stays until [`Self::resume`] or a stop.
    ///
    /// The request cuts a chain on the air (`HW_WIFIMAC_STOP_CUTS_TX_20261118`):
    /// that there is none is the caller's proof. It spins for at most 45 µs
    /// (20, 20 and 5) and masks nothing.
    ///
    /// # Errors
    ///
    /// [`MacBusy`]: the MAC did not go idle, which the hardware must not do.
    pub fn quiet<K: oer_portable_time_contracts_settle::SettleCounter + ?Sized>(
        &mut self,
        counter: &K,
    ) -> Result<(), MacBusy> {
        self.wifi_mac_hal().quiet(counter)
    }

    /// Open the MAC's interrupt bank for the causes that its handler serves, what stood in either
    /// bank cleared before it.
    pub fn open_interrupts(&mut self) {
        self.access.registers.mac.open_interrupts();
    }

    /// The powers of the channel that the PHY was moved to, the MAC quiet. The vendor writes them
    /// (`hal_init_tx_pwr`) behind its MAC's release, so between the two it may answer by the last
    /// channel's; ours goes before the release. The pair `move-powers` holds the difference.
    /// SOURCE: `BLOB_LIBPP_MAC_CHANNEL_SWITCH`; the owner's word, 2026-12-24.
    pub fn set_powers(&mut self, powers: &TxPowerTable) {
        self.access.registers.mac.init_transmit_power(powers);
    }

    /// Let the MAC run again: the stop request released, then the
    /// no-power-save REGDMA link selected; nothing read.
    pub fn resume(&mut self) {
        self.wifi_mac_hal().resume();
    }
}

/// The MAC as its reset or its clocking left it: what Wi-Fi's body gives back. At its reset
/// the walker's enable stands, and nothing of the block is asked again before
/// its next first reset ([`WifiOn::first_reset`]), which is made with the
/// clocks on.
///
/// A MAC whose core is open is not at rest, nor is one only asked to stop:
///
/// ```compile_fail,E0277
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{MacAtRest, OpenMac};
/// fn rest(running: OpenMac) -> MacAtRest {
///     running.into()
/// }
/// ```
///
/// ```compile_fail,E0277
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{HaltedMac, MacAtRest};
/// fn rest(halted: HaltedMac) -> MacAtRest {
///     halted.into()
/// }
/// ```
#[must_use = "Wi-Fi's body gives the MAC back at rest"]
pub struct MacAtRest<M: MacPlacement = Chip> {
    access: RadioAccess<M, Unreset<M::Mac>>,
}

impl<M: MacPlacement> MacAtRest<M> {
    /// The MAC's registers, to read.
    pub const fn readings(&self) -> &RadioAccess<M, Unreset<M::Mac>> {
        &self.access
    }
}

impl<M: MacPlacement> From<UnresetMac<M>> for MacAtRest<M> {
    fn from(mac: UnresetMac<M>) -> Self {
        Self { access: mac.access }
    }
}

impl<M: MacPlacement> From<ResetMac<M>> for MacAtRest<M> {
    fn from(mac: ResetMac<M>) -> Self {
        Self {
            access: mac.access.bring(AtReset::at_rest),
        }
    }
}

/// The MAC's part on its way to its block's reset, nothing of it running. It is one of two:
///
/// - of a run, by [`Self::halt`]: its interrupt banks were closed and its stop request was made after
///   the walker's edge and held; the right to the queues ended with it;
/// - of a start that did not end in a run, by its giving up: since its last reset its core was never
///   opened, its walker was switched off before it was asked anything, its banks were not opened and
///   no ring was published. So there is nothing to stop, and the reset ends its request.
///
/// Only [`WifiOn::reset_halted`] takes it and gives
/// the MAC back at its reset, so the ring and the queues' chains, whose release
/// borrows that, are not released while the MAC is not given away.
#[must_use = "Wi-Fi's level resets the halted MAC's block"]
pub struct HaltedMac<M: MacPlacement = Chip> {
    pub(crate) access: RadioAccess<M, Halted<M::Mac>>,
}

impl<M: MacPlacement> HaltedMac<M> {
    /// Halt the MAC after the walker's `edge`: its timers stopped, which the block's reset does
    /// not reach (the station's TBTT and TSF, the access point's TSF); then both its interrupt banks closed and what stands in
    /// them cleared, what the walker raised last among it; then its stop asked and held on
    /// `counter` for [`MAC_STOP_HOLD`](oer_ip_espressif_wifi_mac_block::MAC_STOP_HOLD).
    /// Nothing is read: a MAC that never goes idle is halted as a healthy one.
    /// The line of the MAC's handler is closed before, by its holder.
    pub fn halt<Q, K: oer_portable_time_contracts_settle::SettleCounter + ?Sized>(
        open: OpenMac<M, Q>,
        edge: WalkerEdge<M::Mac>,
        counter: &K,
    ) -> Self {
        let OpenMac { mut access } = open;
        access.registers.power.stop_timers();
        Self {
            access: access.bring(|mac| mac.halt(edge, counter)),
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<'r, R: LendsRadio> WifiOn<'r, R> {
    /// Wi-Fi taken as on over `over`, for a run over a journal: nothing is
    /// written for it.
    pub const fn for_journal(over: &'r mut R) -> Self {
        Self { over }
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<M: MacPlacement> OpenMac<M> {
    /// `access` taken as an open MAC, for a run over a journal: nothing is
    /// written for it.
    pub const fn for_journal(access: RadioAccess<M>) -> Self {
        Self::of(access)
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<M: MacPlacement> ResetMac<M> {
    /// `access` taken as a MAC at its reset, for a host model of the stop,
    /// which reset no block.
    pub fn for_journal(access: RadioAccess<M>) -> Self {
        Self {
            access: access.bring(|mac| AtReset::of_modelled(mac.into_modelled())),
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<M: MacPlacement> WifiOff<M> {
    /// Wi-Fi off over a journal's MAC registers.
    pub(crate) const fn of_registers(mac: UnresetRegisters<M>) -> Self {
        Self { mac }
    }
}

#[cfg(test)]
mod tests;
