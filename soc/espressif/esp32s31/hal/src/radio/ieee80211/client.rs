//! Wi-Fi's level over the shared radio: its power and its clocks, as one
//! guard, and the MAC's part, whose type says what its block is.
//!
//! The concurrent split hands Wi-Fi its MAC partition (its interrupt banks
//! are the root's to hand out: the MAC bank's events to its handler, its
//! enable word to the receive port); the modem clocks and every shared
//! register stay with the radio's domain.
//!
//! [`WifiOff::on`] is the one way to have Wi-Fi on: its power-up (its power
//! gate, its low-power clock, its block's reset), then its module's clocks
//! through the modem clock accounting, for the length of a body. The body is
//! given the MAC's part and gives it back at rest ([`MacAtRest`]), or it does
//! not compile. Every way out of it takes the level down: the clocks, then
//! the power. Neither waits, and neither can refuse.
//!
//! | Part | What its block is | What it offers |
//! |---|---|---|
//! | [`UnresetMac`] | clocked, not reset since | its first reset; to be given back |
//! | [`ResetMac`] | just reset | one cold preparation; to be given back |
//! | [`ColdMac`] | being prepared | the preparation's registers; to be given back |
//! | [`PreparedMac`] | prepared, its core closed | the core's opening; to be given back |
//! | [`RadioAccess`] | its core open | the port's operations |
//! | [`HaltedMac`] | asked to stop | its reset, by [`WifiOn`] alone |
//!
//! A MAC whose core is open comes back only through its halt and its block's
//! reset.
//!
//! The runtime MAC HAL needs no radio domain, because the Wi-Fi hot path
//! touches Wi-Fi registers only.

use crate::radio::ieee80211::registers::{
    Chip, MacPlacement, WifiRadioRegisters, WifiRxDmaRegisters,
};
use crate::radio::phy::{frequency::PhyChannelWidth, registers::RadioPlacement};
use crate::{
    radio::domain::RadioDomain,
    radio::ieee80211::{
        init::{MacBlockReset, MacPrepared, MacStopReset},
        mac::{MacCoreOpen, WifiMacColdHal},
        station_wake::StationWakeState,
        tx_queue::TxQueues,
    },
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
    mac: WifiRadioRegisters<M>,
}

impl WifiOff {
    /// Take the partition of a concurrent split: Wi-Fi, and the receive
    /// walker's registers by value, which the receive ring's parts hold
    /// (`RxRingParts`). This performs no MMIO.
    pub fn from_partition(partition: WifiPartition) -> (Self, WifiRxDmaRegisters) {
        let (mac, rx_dma) = partition.into_parts();
        (
            Self {
                mac: WifiRadioRegisters::new(mac),
            },
            rx_dma,
        )
    }

    /// Return the partition, with the walker's registers. This performs no
    /// MMIO.
    pub fn into_partition(self, rx_dma: WifiRxDmaRegisters) -> WifiPartition {
        WifiPartition::from_parts(self.mac.into_partition(), rx_dma)
    }
}

impl<M: MacPlacement> WifiOff<M> {
    /// Wi-Fi on for the length of `body`, over the radio `over` lends, after
    /// the PHY's registration.
    ///
    /// Up: its power gate opens first, its low-power clock is selected, its
    /// baseband and MAC are reset, and its module's clocks go on through the
    /// modem clock accounting, which switches on only what no other module
    /// holds. Down, at the body's end or at this future's: the clocks, the
    /// low-power clock at its reset values, the power gate last.
    ///
    /// The body is given the MAC, its block not reset since the clocks came
    /// on, and gives it back at rest. This future is pinned where it is made.
    ///
    /// A future let go in its middle takes the level down too, and loses the
    /// MAC's part, which the body had: nothing drops an operation on hardware.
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
            access: RadioAccess::from_clocked(mac, StationWakeState::default()),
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
        let radio = level.over.radio();
        radio.power_up_wifi();
        radio.enable_wifi_clocks();
        level
    }
}

impl<R: LendsRadio> Drop for Level<'_, R> {
    fn drop(&mut self) {
        let radio = self.over.radio();
        radio.release_wifi_clocks();
        radio.power_down_wifi();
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
    ) -> ResetMac<M> {
        let UnresetMac { access } = mac;
        ResetMac {
            access,
            reset: self.over.radio().reset_wifi_mac_block(width),
        }
    }

    /// The reset that ends every stop, after the walker's edge and the MAC's
    /// stop request and its hold, which `halted` is: the same writes as
    /// [`Self::first_reset`]. The reset, not the MAC's activity, proves that the
    /// hardware no longer writes: with the MAC come the proofs the receive
    /// ring's release and the transmit queues' retirement take.
    ///
    /// A running MAC is not reset:
    ///
    /// ```compile_fail,E0308
    /// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{LendsRadio, WifiOn};
    /// use oer_soc_espressif_esp32s31_hal::radio::phy::frequency::PhyChannelWidth;
    /// use oer_soc_espressif_esp32s31_hal::system::owner::RadioAccess;
    /// fn reset<R: LendsRadio>(on: &mut WifiOn<'_, R>, running: RadioAccess) {
    ///     let _ = on.reset_halted(running, PhyChannelWidth::Mhz20);
    /// }
    /// ```
    pub fn reset_halted<M: MacPlacement>(
        &mut self,
        halted: HaltedMac<M>,
        width: PhyChannelWidth,
    ) -> (ResetMac<M>, MacStopReset) {
        let HaltedMac { access } = halted;
        (
            ResetMac {
                access,
                reset: self.over.radio().reset_wifi_mac_block(width),
            },
            MacStopReset::after_stop(),
        )
    }
}

/// The MAC clocked, its block not reset since.
#[must_use = "Wi-Fi's body gives the MAC back at rest"]
pub struct UnresetMac<M: MacPlacement = Chip> {
    access: RadioAccess<M>,
}

/// The MAC, its block just reset: what one cold preparation takes.
#[must_use = "Wi-Fi's body gives the MAC back at rest"]
pub struct ResetMac<M: MacPlacement = Chip> {
    access: RadioAccess<M>,
    reset: MacBlockReset,
}

impl<M: MacPlacement> ResetMac<M> {
    /// The MAC's registers, to read.
    pub const fn readings(&self) -> &RadioAccess<M> {
        &self.access
    }

    /// The MAC's registers, for the transmit half's retirement, which settles
    /// the chains the reset ended over them. The core is held: nothing starts.
    pub const fn access(&mut self) -> &mut RadioAccess<M> {
        &mut self.access
    }
}

impl<M: MacPlacement> ResetMac<M> {
    /// The MAC on its cold preparation, and the reset's proof, which the one
    /// preparation takes ([`initialize_wifi_mac`](crate::radio::ieee80211::init::initialize_wifi_mac)).
    pub fn into_cold(self) -> (ColdMac<M>, MacBlockReset) {
        let Self { access, reset } = self;
        (ColdMac { access }, reset)
    }
}

/// The MAC on its cold preparation: its core held, nothing of it started. A
/// preparation that failed gives it back at rest as it is: the next power-up
/// resets its block before its clocks.
#[must_use = "Wi-Fi's body gives the MAC back at rest"]
pub struct ColdMac<M: MacPlacement = Chip> {
    access: RadioAccess<M>,
}

impl ColdMac {
    /// The preparation's registers, the walker's lent for its two
    /// `RX_CONTROL` edges.
    pub fn hal<'a>(&'a mut self, rx_dma: &'a mut WifiRxDmaRegisters) -> WifiMacColdHal<'a> {
        WifiMacColdHal::from_partition(&mut self.access.registers, rx_dma)
    }
}

impl<M: MacPlacement> ColdMac<M> {
    /// The MAC prepared: `prepared` is the preparation's proof.
    pub fn prepared(self, prepared: MacPrepared) -> PreparedMac<M> {
        PreparedMac {
            access: self.access,
            prepared,
        }
    }
}

/// The MAC prepared, its core held: nothing of it runs.
#[must_use = "Wi-Fi's body gives the MAC back at rest"]
pub struct PreparedMac<M: MacPlacement = Chip> {
    access: RadioAccess<M>,
    prepared: MacPrepared,
}

impl<M: MacPlacement> PreparedMac<M> {
    /// Open the core ([`WifiMacHal::open_core`](crate::radio::ieee80211::mac::WifiMacHal::open_core)):
    /// the MAC's registers for the port, the proof the ring's cold publication
    /// takes, and the queues' idle rights. From here the MAC is at rest again
    /// only through its halt and its block's reset.
    pub fn open_core(self) -> (RadioAccess<M>, MacCoreOpen, TxQueues) {
        let Self {
            mut access,
            prepared,
        } = self;
        let (core, queues) = access.wifi_mac_hal().open_core(prepared);
        (access, core, queues)
    }
}

/// The MAC with nothing of it running: what Wi-Fi's body gives back.
///
/// A MAC whose core is open is not at rest, nor is one only asked to stop:
///
/// ```compile_fail,E0277
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::MacAtRest;
/// use oer_soc_espressif_esp32s31_hal::system::owner::RadioAccess;
/// fn rest(running: RadioAccess) -> MacAtRest {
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
    access: RadioAccess<M>,
}

impl<M: MacPlacement> MacAtRest<M> {
    /// The MAC's registers, to read.
    pub const fn readings(&self) -> &RadioAccess<M> {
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
        Self { access: mac.access }
    }
}

impl<M: MacPlacement> From<ColdMac<M>> for MacAtRest<M> {
    fn from(mac: ColdMac<M>) -> Self {
        Self { access: mac.access }
    }
}

impl<M: MacPlacement> From<PreparedMac<M>> for MacAtRest<M> {
    fn from(mac: PreparedMac<M>) -> Self {
        Self { access: mac.access }
    }
}

/// The MAC's part on its way to its block's reset: the registers of a MAC
/// whose stop request was made after the walker's edge and held. Only
/// [`WifiOn::reset_halted`] takes it and gives the MAC back reset, so the ring
/// and the queues, whose release takes that reset, are not released while the
/// MAC is not given away.
#[must_use = "Wi-Fi's level resets the halted MAC's block"]
pub struct HaltedMac<M: MacPlacement = Chip> {
    pub(crate) access: RadioAccess<M>,
}

impl<M: MacPlacement> HaltedMac<M> {
    /// Halt the MAC after the walker's `edge`: its stop asked and held on
    /// `counter` for [`MAC_STOP_HOLD`](crate::radio::ieee80211::mac::MAC_STOP_HOLD).
    /// Nothing is read: a MAC that never goes idle is halted as a healthy one.
    pub fn halt<K: oer_portable_time_contracts_settle::SettleCounter + ?Sized>(
        mut access: RadioAccess<M>,
        edge: crate::radio::ieee80211::dma::receive::WalkerEdge,
        counter: &K,
    ) -> Self {
        access.wifi_mac_hal().request_stop(edge, counter);
        Self { access }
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
impl<M: MacPlacement> WifiOff<M> {
    /// Wi-Fi off over a journal's MAC registers.
    pub(crate) const fn of_registers(mac: WifiRadioRegisters<M>) -> Self {
        Self { mac }
    }
}

#[cfg(test)]
mod tests;
