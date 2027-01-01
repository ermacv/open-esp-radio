//! Wi-Fi's level over the shared radio: its power and its clocks, as one
//! guard, and the MAC's part, whose type says what its block is.
//!
//! The concurrent split hands Wi-Fi its MAC partition, the enables of the MAC's two interrupt
//! banks among it (the root hands the first bank's events to its handler); the modem clocks and
//! every register that others share stay with their owners.
//!
//! [`WifiOff::on`] is the one way to have Wi-Fi on: its module's clocks
//! through the modem clock accounting, with which the modem's register bus is
//! open, then its power-up (the clock gate of its power's block, its low-power clock), for the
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
//! Each is the one [`RadioAccess`], the MAC in the state that its unit names
//! ([`oer_ip_espressif_wifi_mac_block`]) beside Wi-Fi's words of the other blocks: what a state
//! offers is written once, in the unit, and here stands what writes the two together.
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
use oer_ip_espressif_modem_pwr_block::registers::WifiWords;
use oer_ip_espressif_wifi_mac_block::{
    AtReset, Halted, Off, Open, Prepared, Ready, Starting, TxPowerTable, Unreset,
    receive::{RxRing, RxRingParts, Walker, WalkerEdge, WalkerEnabled, WalkerStart},
    transmit::{Sends, TxQueues},
};
use oer_portable_machine_mmio::On;
use oer_portable_memory_dma::arena::Brand;
use oer_portable_memory_placement::Occupied;

use crate::places::MacPlaces;
use crate::registers::WifiPartition;
use crate::registers::{MacPowerInterrupts, RadioAccess, WifiRxDmaRegisters, WithMac};
use oer_ip_espressif_wifi_bb_block::channel::PhyChannelWidth;
use oer_portable_machine_mmio::ChipPlaces;
use oer_soc_espressif_esp32s31_drivers_radio_clocks::ShowsWifiBus;
use oer_soc_espressif_esp32s31_drivers_radio_clocks::{
    RadioClocks, WifiBusHeld, WifiHeld, WifiMacLine,
};
use oer_soc_espressif_esp32s31_hal::layouts::DmaWindow;

/// What Wi-Fi's level stands on: the radio's clocks, which others hold beside it, and whoever has words in the MAC's
/// block. The session implements it over the PHY's guard: it alone knows both sides.
pub trait LendsRadio {
    /// Where the registers live.
    type Placement: MacPlaces;

    /// The radio's clocks.
    fn clocks(&mut self) -> &mut RadioClocks<Self::Placement>;

    /// Write back the words of others in the MAC's block, which its reset has just cleared, for a
    /// channel of `width`. Wi-Fi's register bus is open, as `wifi` shows. Only the reset asks for it, in one
    /// operation with its pulse ([`WifiOn::first_reset`], [`WifiOn::reset_halted`]).
    fn write_back(&mut self, width: PhyChannelWidth, wifi: &WifiBusHeld);
}

/// Wi-Fi off: its MAC's registers, neither powered nor clocked.
///
/// Construction performs no MMIO.
#[must_use = "the Wi-Fi client retains its radio partition"]
pub struct WifiOff<M: MacPlaces = ChipPlaces> {
    mac: MacAtRest<M>,
}

impl<M: MacPlaces> WifiOff<M> {
    /// Take the partition of a concurrent split: Wi-Fi, and the receive
    /// walker's registers by value, which the receive ring's parts hold
    /// (`RxRingParts`). This performs no MMIO.
    pub fn from_partition(partition: WifiPartition<M>) -> (Self, WifiRxDmaRegisters<M>) {
        let (mac, rx_dma) = RadioAccess::new(partition);
        (Self { mac }, rx_dma)
    }
}

impl<M: MacPlaces> WifiOff<M> {
    /// Wi-Fi on for the length of `body`, over the radio `over` lends, after
    /// the PHY's registration.
    ///
    /// Up: its module's clocks go on through the modem clock accounting, which
    /// switches on only what no other module holds and opens the modem's
    /// register bus at the first hold of anything; then the clock gate of its power's block opens
    /// and its low-power clock is selected. The baseband was reset at its
    /// clock's first hold. Last, behind the proof of all that, the WDEVPWR interrupt bank is closed.
    /// Down, at the body's end or at this future's: the low-power clock at its
    /// reset values, the clock gate of its power's block, the module's clocks last.
    ///
    /// The body is given the MAC, its block not reset since the clocks came
    /// on, and gives it back at rest. This future is pinned where it is made.
    ///
    /// It lies in the place of its task, which awaits it to its end: nothing
    /// drops an operation on hardware. Whoever wants the radio back asks for
    /// it (the session's `Release`), and the body returns.
    ///
    /// ```no_run
    /// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::{LendsRadio, WifiOff};
    /// use oer_portable_machine_mmio::ChipPlaces;
    /// async fn powered<R: LendsRadio<Placement = ChipPlaces>>(wifi: WifiOff, phy: &mut R) -> WifiOff {
    ///     let (wifi, ()) = wifi.on(phy, async |_on, mac| (mac.into(), ())).await;
    ///     wifi
    /// }
    /// ```
    ///
    /// There is no way out without the MAC:
    ///
    /// ```compile_fail,E0308
    /// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::{LendsRadio, WifiOff};
    /// use oer_portable_machine_mmio::ChipPlaces;
    /// async fn powered<R: LendsRadio<Placement = ChipPlaces>>(wifi: WifiOff, phy: &mut R) {
    ///     let _ = wifi.on(phy, async |_on, _mac| ()).await;
    /// }
    /// ```
    ///
    /// What Wi-Fi is on over does not end under it:
    ///
    /// ```compile_fail,E0505
    /// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::{LendsRadio, WifiOff};
    /// use oer_portable_machine_mmio::ChipPlaces;
    /// async fn powered<R: LendsRadio<Placement = ChipPlaces>>(wifi: WifiOff, mut phy: R) {
    ///     let on = wifi.on(&mut phy, async |_on, mac| (mac.into(), ()));
    ///     drop(phy);
    ///     let _ = on.await;
    /// }
    /// ```
    pub async fn on<R: LendsRadio<Placement = M>, T>(
        self,
        over: &mut R,
        body: impl AsyncFnOnce(&mut WifiOn<'_, R>, UnresetMac<M>) -> (MacAtRest<M>, T),
    ) -> (Self, T) {
        let Self { mac } = self;
        let (level, mac) = Level::up(over, mac);
        let mut on = WifiOn {
            over: &mut *level.over,
            bus: level.held.bus(),
        };
        let (mac, out) = body(&mut on, mac).await;
        (Self { mac }, out)
    }
}

/// Wi-Fi's power and clocks: up while it lives.
struct Level<'r, R: LendsRadio> {
    over: &'r mut R,
    /// The clocks' own word that they are on.
    held: WifiHeld,
}

impl<'r, R: LendsRadio> Level<'r, R> {
    /// The writes of the way up neither wait nor refuse, so nothing lies between them and the guard; `mac` is
    /// reached behind the last of them.
    fn up(over: &'r mut R, mac: MacAtRest<R::Placement>) -> (Self, UnresetMac<R::Placement>) {
        let held = over.clocks().switch_wifi_on();
        let level = Self { over, held };
        let mac = mac.clocked(&level.held);
        (level, mac)
    }
}

impl<R: LendsRadio> Drop for Level<'_, R> {
    fn drop(&mut self) {
        self.over.clocks().switch_wifi_off(&self.held);
    }
}

/// Wi-Fi on, as the body of [`WifiOff::on`] has it.
#[must_use = "Wi-Fi is on for the length of its body"]
pub struct WifiOn<'r, R: LendsRadio> {
    over: &'r mut R,
    /// Its module is held for the length of its body.
    bus: &'r WifiBusHeld,
}

impl<'r, R: LendsRadio> WifiOn<'r, R> {
    /// Wi-Fi over `over`, for whoever shows its register bus open. On the chip that is Wi-Fi's own level alone, whose
    /// proof is lent with what it is on over; over a test's memories any value shows it.
    ///
    /// ```compile_fail,E0277
    /// use oer_portable_machine_mmio::ChipPlaces;
    /// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::{LendsRadio, WifiOn};
    /// use oer_soc_espressif_esp32s31_drivers_radio_clocks::WithPhy;
    /// fn on<R: LendsRadio<Placement = ChipPlaces>>(over: &mut R, phy: &WithPhy) {
    ///     let _ = WifiOn::opened(over, phy);
    /// }
    /// ```
    pub const fn opened(over: &'r mut R, bus: &'r impl ShowsWifiBus<R::Placement>) -> Self {
        Self {
            over,
            bus: WifiBusHeld::shown(bus),
        }
    }
}

impl<R: LendsRadio> WifiOn<'_, R> {
    /// What Wi-Fi is on over: the registered PHY.
    pub fn over(&mut self) -> &mut R {
        self.over
    }

    /// The same, with the proof that Wi-Fi's register bus is open: a tuning for Wi-Fi asks for it, since it writes Wi-Fi's
    /// own words. It is lent no longer than this borrow, so no longer than Wi-Fi is on.
    ///
    /// ```compile_fail,E0515
    /// use oer_soc_espressif_esp32s31_drivers_radio_clocks::WifiBusHeld;
    /// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::{LendsRadio, WifiOn};
    /// fn kept<R: LendsRadio>(mut on: WifiOn<'_, R>) -> &'static WifiBusHeld {
    ///     on.over_and_bus().1
    /// }
    /// ```
    pub const fn over_and_bus(&mut self) -> (&mut R, &WifiBusHeld) {
        (self.over, self.bus)
    }

    /// Reset the MAC's block and have the others' words in it written back, for a channel of
    /// `width`. The pulse is the MAC's own, by the line that the clocks lend.
    fn pulse<T>(
        &mut self,
        width: PhyChannelWidth,
        pulse: impl for<'l> FnOnce(&WifiMacLine<'l, <R::Placement as oer_soc_espressif_esp32s31_drivers_radio_clocks::places::ClockPlaces>::ModemSystem>) -> T,
    ) -> T {
        let mac = pulse(&self.over.clocks().mac_reset(self.bus));
        // Nothing of it before the pulse, which would clear it.
        self.over.write_back(width, self.bus);
        mac
    }

    /// The first reset of the MAC's block since its clocks came on, and the
    /// write-back of what the block's other owners keep in it, for a channel of
    /// `width`. A few writes and one read, with no wait and no failure.
    ///
    /// The pulse is `modem_clock_module_mac_reset(PERIPH_WIFI_MODULE)`'s,
    /// through `modem_syscon_ll_reset_wifimac`; the write-back is
    /// [`LendsRadio::write_back`].
    pub fn first_reset(
        &mut self,
        mac: UnresetMac<R::Placement>,
        width: PhyChannelWidth,
    ) -> ResetMac<R::Placement> {
        mac.bring(|mac| self.pulse(width, |line| mac.first_reset(line)))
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
    /// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::{LendsRadio, OpenMac, WifiOn};
    /// use oer_ip_espressif_wifi_bb_block::channel::PhyChannelWidth;
    /// fn reset<R: LendsRadio>(on: &mut WifiOn<'_, R>, running: OpenMac) {
    ///     let _ = on.reset_halted(running, PhyChannelWidth::Mhz20);
    /// }
    /// ```
    pub fn reset_halted(
        &mut self,
        halted: HaltedMac<R::Placement>,
        width: PhyChannelWidth,
    ) -> ResetMac<R::Placement> {
        let mut mac = halted.bring(|mac| self.pulse(width, |line| mac.reset(line)));
        mac.erase_keys();
        mac
    }
}

/// The MAC clocked, its block not reset since.
pub type UnresetMac<M = ChipPlaces> = RadioAccess<
    M,
    Unreset<<M as oer_soc_espressif_esp32s31_drivers_radio_clocks::places::ClockPlaces>::WifiMac>,
>;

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
/// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::{MacAtRest, ResetMac};
/// fn twice(mac: ResetMac) -> (MacAtRest, MacAtRest) {
///     (mac.into(), mac.into())
/// }
/// ```
///
/// Only [`WifiOn`]'s resets make one:
///
/// ```compile_fail,E0616
/// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::ResetMac;
/// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::registers::RadioAccess;
/// fn made(open: RadioAccess) -> ResetMac {
///     ResetMac { mac: open.mac }
/// }
/// ```
///
/// It offers its readings alone, so that nothing of a MAC that was not
/// prepared is started:
///
/// ```compile_fail,E0599
/// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::ResetMac;
/// fn resumed(mut mac: ResetMac) {
///     mac.mac_mut();
/// }
/// ```
pub type ResetMac<M = ChipPlaces> = RadioAccess<
    M,
    AtReset<<M as oer_soc_espressif_esp32s31_drivers_radio_clocks::places::ClockPlaces>::WifiMac>,
>;

impl<M: MacPlaces> RadioAccess<M, AtReset<M::WifiMac>> {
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
        self.mac.erase_key_table();
    }

    /// Release `ring`, which was published over this MAC before its reset: its parts and its
    /// place, empty ([`RxRing::release`]).
    pub fn release_ring<
        'p,
        B: Brand<Window = DmaWindow>,
        const BYTES: usize,
        const N: usize,
        W: Walker<DmaWindow, Placement = M::WifiMac>,
    >(
        &self,
        ring: Occupied<'p, RxRing<B, BYTES, N, W>>,
    ) -> (
        RxRingParts<B, BYTES, N, W>,
        &'p mut MaybeUninit<RxRing<B, BYTES, N, W>>,
    ) {
        RxRing::release(ring, &self.mac)
    }

    /// The queues, for the transmit half's retirement: its device settles the
    /// chains the reset ended.
    pub const fn retiring(&mut self) -> TxQueues<'_, M::WifiMac, DmaWindow> {
        self.mac.retiring()
    }
}

/// The MAC prepared, its walker off and its core held: nothing of it runs.
///
/// Only a preparation makes one, and an opening takes it, so no core opens by
/// a preparation of an earlier run:
///
/// ```compile_fail,E0382
/// use oer_ip_espressif_wifi_mac_block::TxPowerTable;
/// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::{OpenMac, PreparedMac};
/// fn twice(prepared: PreparedMac, powers: &TxPowerTable) -> (OpenMac, OpenMac) {
///     (prepared.open(powers), prepared.open(powers))
/// }
/// ```
///
/// ```compile_fail,E0616
/// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::PreparedMac;
/// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::registers::RadioAccess;
/// fn made(open: RadioAccess) -> PreparedMac {
///     PreparedMac { mac: open.mac }
/// }
/// ```
pub type PreparedMac<M = ChipPlaces> = RadioAccess<
    M,
    Prepared<<M as oer_soc_espressif_esp32s31_drivers_radio_clocks::places::ClockPlaces>::WifiMac>,
>;

/// The MAC asked to start, its walker off and its core closed.
///
/// It does not go to rest as it is, for its request stands:
///
/// ```compile_fail,E0277
/// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::{MacAtRest, StartingMac};
/// fn rest(starting: StartingMac) -> MacAtRest {
///     starting.into()
/// }
/// ```
///
/// nor does a prepared one:
///
/// ```compile_fail,E0277
/// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::{MacAtRest, PreparedMac};
/// fn rest(prepared: PreparedMac) -> MacAtRest {
///     prepared.into()
/// }
/// ```
pub type StartingMac<M = ChipPlaces> = RadioAccess<
    M,
    Starting<<M as oer_soc_espressif_esp32s31_drivers_radio_clocks::places::ClockPlaces>::WifiMac>,
>;

/// The MAC ready to be configured, its walker off and its core closed.
pub type ReadyMac<M = ChipPlaces> = RadioAccess<
    M,
    Ready<<M as oer_soc_espressif_esp32s31_drivers_radio_clocks::places::ClockPlaces>::WifiMac>,
>;

impl<M: MacPlaces> RadioAccess<M, Starting<M::WifiMac>> {
    /// Give it up: nothing is written, since nothing of it runs ([`HaltedMac`]).
    pub fn give_up(self) -> HaltedMac<M> {
        self.bring(Starting::give_up)
    }
}

impl<M: MacPlaces> RadioAccess<M, Prepared<M::WifiMac>> {
    /// Give it up: nothing is written, since nothing of it runs ([`HaltedMac`]).
    pub fn give_up(self) -> HaltedMac<M> {
        self.bring(Prepared::give_up)
    }

    /// Open the core, clocked, its runtime stop held, before the receive
    /// ring's cold publication writes BASE. From here the MAC is at rest again
    /// only through its halt and its block's reset.
    ///
    /// `powers` are the tuned channel's, written before the core opens: the MAC has them before it
    /// can answer anything by itself.
    pub fn open(self, powers: &TxPowerTable) -> OpenMac<M> {
        self.bring(|mac| mac.open(powers)).timers_may_run()
    }
}

/// The MAC, its core open: what the ring is published over, and what a port's
/// run works with, its keys, its agreements, its rules and its readings among it. It holds the right
/// to the four transmit queues, `Q`, until its halt.
pub type OpenMac<M = ChipPlaces, Q = Sends> = RadioAccess<
    M,
    Open<<M as oer_soc_espressif_esp32s31_drivers_radio_clocks::places::ClockPlaces>::WifiMac, Q>,
>;

impl<M: MacPlaces> RadioAccess<M, Open<M::WifiMac>> {
    /// The core is open: the MAC's timers may run.
    fn timers_may_run(mut self) -> Self {
        self.power.open_timers(WithMac::of(&self.mac));
        self
    }

    /// The four transmit queues.
    #[optimize(speed)] pub const fn transmit(&mut self) -> TxQueues<'_, M::WifiMac, DmaWindow> {
        self.mac.transmit()
    }
}

impl<M: MacPlaces, Q> RadioAccess<M, Open<M::WifiMac, Q>> {
    /// The MAC, lent: its keys, its agreements, its rules, its quiet, and all else that its unit has
    /// of an open one.
    pub const fn mac_mut(&mut self) -> &mut Open<M::WifiMac, Q> {
        &mut self.mac
    }

    /// Wi-Fi's words of `MODEM_PWR`, lent: the two TSFs, the station's TBTT, the beacon's window and
    /// its priorities.
    pub fn power_words(&mut self) -> WifiWords<On<'_, M::ModemPwr>> {
        self.power.opened(WithMac::of(&self.mac))
    }

    /// The WDEVPWR interrupt bank, lent: closed since Wi-Fi came up, but for what a run opens.
    pub fn power_interrupts(&mut self) -> MacPowerInterrupts<'_, M> {
        self.power_interrupts.opened(WithMac::of(&self.mac))
    }

    /// Publish a receive ring of `parts` over this MAC, in its `place`
    /// ([`RxRing::publish_cold`]).
    pub fn publish_ring<
        'p,
        const LONGEST: usize,
        B: Brand<Window = DmaWindow>,
        const BYTES: usize,
        const N: usize,
        W: Walker<DmaWindow, Placement = M::WifiMac>,
    >(
        &mut self,
        place: &'p mut MaybeUninit<RxRing<B, BYTES, N, W>>,
        parts: RxRingParts<B, BYTES, N, W>,
    ) -> (
        Occupied<'p, RxRing<B, BYTES, N, W>>,
        WalkerStart<M::WifiMac>,
    ) {
        RxRing::publish_cold::<LONGEST>(place, parts, &mut self.mac)
    }

    /// Release the MAC's receive with the walker started on a published ring:
    /// [`Self::resume`]'s writes.
    pub fn start_receive(&mut self, _walker: &WalkerEnabled<M::WifiMac>) {
        self.resume();
    }

    /// The powers of the channel, of a MAC that is quiet behind a move of the PHY, or that runs, as its network says of a
    /// limit: the vendor writes them so too (complete `libnet80211[ieee80211_ioctl.o]::wifi_set_max_tpw`). Behind a move he writes them
    /// (`hal_init_tx_pwr`) behind its MAC's release, so between the two it may answer by the last
    /// channel's; ours goes before the release. The pair `move-powers` holds the difference.
    /// SOURCE: `BLOB_LIBPP_MAC_CHANNEL_SWITCH`; the owner's word, 2026-12-24.
    pub fn set_powers(&mut self, powers: &TxPowerTable) {
        self.mac.init_transmit_power(powers);
    }

    /// Let the MAC run again: the stop request released, then the
    /// no-power-save REGDMA link selected; nothing read.
    ///
    /// SOURCE: complete pinned `libpp[if_hwctrl.o]::ic_mac_init`:
    /// `hal_mac_init`, then `pwr_hal_select_wifimac_regdma_link`
    /// (`BLOB_LIBPP_MAC_CHANNEL_SWITCH`).
    pub fn resume(&mut self) {
        self.mac.release_stop_without_power_save();
        self.power_words().select_wifi_no_power_save_regdma_link();
    }

    /// Halt the MAC after the walker's `edge`: its timers stopped, which the block's reset does
    /// not reach (the station's TBTT and TSF, the access point's TSF); then both its interrupt banks closed and what stands in
    /// them cleared, what the walker raised last among it; then its stop asked and held on
    /// `counter` for [`MAC_STOP_HOLD`](oer_ip_espressif_wifi_mac_block::MAC_STOP_HOLD).
    /// Nothing is read: a MAC that never goes idle is halted as a healthy one.
    /// The line of the MAC's handler is closed before, by its holder.
    pub fn halt<K: oer_portable_time_contracts_settle::SettleCounter + ?Sized>(
        mut self,
        edge: WalkerEdge<M::WifiMac>,
        counter: &K,
    ) -> HaltedMac<M> {
        self.power.stop_timers();
        self.bring(|mac| mac.halt(edge, counter))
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
/// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::{MacAtRest, OpenMac};
/// fn rest(running: OpenMac) -> MacAtRest {
///     running.into()
/// }
/// ```
///
/// ```compile_fail,E0277
/// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::client::{HaltedMac, MacAtRest};
/// fn rest(halted: HaltedMac) -> MacAtRest {
///     halted.into()
/// }
/// ```
pub type MacAtRest<M = ChipPlaces> = RadioAccess<
    M,
    Off<<M as oer_soc_espressif_esp32s31_drivers_radio_clocks::places::ClockPlaces>::WifiMac>,
>;

impl<M: MacPlaces> From<UnresetMac<M>> for MacAtRest<M> {
    fn from(mac: UnresetMac<M>) -> Self {
        mac.bring(Unreset::off)
    }
}

impl<M: MacPlaces> From<ResetMac<M>> for MacAtRest<M> {
    fn from(mac: ResetMac<M>) -> Self {
        mac.bring(AtReset::off)
    }
}

/// The MAC's part on its way to its block's reset, nothing of it running. It is one of two:
///
/// - of a run, by [`OpenMac`]'s halt ([`RadioAccess::halt`]): its interrupt banks were closed and its stop request was made after
///   the walker's edge and held; the right to the queues ended with it;
/// - of a start that did not end in a run, by its giving up: since its last reset its core was never
///   opened, its walker was switched off before it was asked anything, its banks were not opened and
///   no ring was published. So there is nothing to stop, and the reset ends its request.
///
/// Only [`WifiOn::reset_halted`] takes it and gives
/// the MAC back at its reset, so the ring and the queues' chains, whose release
/// borrows that, are not released while the MAC is not given away.
pub type HaltedMac<M = ChipPlaces> = RadioAccess<
    M,
    Halted<<M as oer_soc_espressif_esp32s31_drivers_radio_clocks::places::ClockPlaces>::WifiMac>,
>;

#[cfg(any(test, feature = "test-support"))]
impl<M: MacPlaces> RadioAccess<M, Open<M::WifiMac>> {
    /// The MAC taken as that of a run, whose timers may run too: as [`Self::modelled`].
    pub fn modelled_run(self) -> Self {
        self.timers_may_run()
    }
}

#[cfg(test)]
mod tests;
