//! The Wi-Fi MAC register owners and their operations.
//!
//! The owners hold the PAC's generated Wi-Fi MAC parts, as the root's partition gives them
//! ([`WifiPartition`]); every operation is a sequence of
//! the parts' field accessors, each vendor step with its `SOURCE:`. The
//! owners are generic over where the parts live ([`MacPlaces`]): the chip
//! by default, or a journal's memories in a test, which runs the same operations.

use oer_ip_espressif_modem_pwr_block::{
    MacLocalTime, MacPowerInterruptRegisters, MacTime, ShutPowerInterrupts, WifiPowerWords,
};
use oer_ip_espressif_wifi_bb_block::registers::{
    LowRateReceiver, NoiseFloor, clocks as baseband, conditions::Published,
};
use oer_ip_espressif_wifi_mac_block::{
    Mac, Off, Open, Unreset,
    receive::{Limits, ReceiveWalker},
};
use oer_portable_machine_mmio::{On, Placement, Shut};
use oer_portable_values_counter::Reading;

use crate::places::MacPlaces;
use oer_portable_machine_mmio::ChipPlaces;
use oer_soc_espressif_esp32s31_drivers_radio_clocks::WifiHeld;
use oer_soc_espressif_esp32s31_hal::system::radio_parts::{
    MacLocalTimePeripherals, WifiInterruptPeripherals, WifiMacPeripherals, WifiRxDmaPeripherals,
};

/// Wi-Fi's partitions as the chip's root gives them out, and the memory that its receive walker is held to. The MAC is put
/// together of them, once.
#[must_use = "dropping a radio partition permanently loses its register authority"]
pub struct WifiPartition<M: MacPlaces = ChipPlaces> {
    pub mac: WifiMacPeripherals<M>,
    pub rx_dma: WifiRxDmaPeripherals<M>,
    pub interrupts: WifiInterruptPeripherals<M>,
    pub local_time: MacLocalTimePeripherals<M>,
    pub dma: core::ops::Range<usize>,
}

/// There is a MAC with its clocks on, and so the module of Wi-Fi's is held and the clock gate of its power's block is open: a MAC becomes
/// clocked by [`WifiHeld`] alone. It opens what stands beside the MAC: Wi-Fi's words of `MODEM_PWR`
/// (`CLK_WIFIPWR_EN`) and the baseband's receive block, which shares the clock of the MAC's register bus
/// (`CLK_WIFI_APB_EN`, HW_S31_WIFI_BB_BRX_NEEDS_WIFI_APB_20261226).
///
/// ```compile_fail,E0423
/// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::registers::WithMac;
/// let _made = WithMac(());
/// ```
pub struct WithMac(());

impl WithMac {
    /// What `mac` shows, for as long as it is borrowed.
    pub(crate) const fn of<P: Placement>(_mac: &Mac<P>) -> &Self {
        const SHOWN: WithMac = WithMac(());
        &SHOWN
    }
}

impl<M: MacPlaces> RadioAccess<M, Off<M::WifiMac>> {
    /// Wi-Fi's registers of its `partition`, the root's or a test's, and the receive walker's beside them, its MAC held
    /// to the partition's memory. This performs no MMIO.
    pub fn new(partition: WifiPartition<M>) -> (Self, WifiRxDmaRegisters<M>) {
        let WifiPartition {
            mac,
            rx_dma,
            interrupts,
            local_time,
            dma,
        } = partition;
        let access = Self {
            mac: Off::of(
                mac.wifi_mac_words,
                mac.wifi_mac_interrupt_events,
                mac.wifi_mac_second_interrupt_events,
            ),
            power: WifiPowerWords::new(mac.wifi_power_words),
            baseband: mac.wifi_phy_rate_oracle_wifi_bb,
            baseband_rx: mac.wifi_phy_rate_oracle_wifi_bb_brx,
            power_interrupts: ShutPowerInterrupts::new(
                interrupts.wifi_power_interrupt_enable,
                interrupts.wifi_power_interrupt_events,
            ),
            local_time: MacLocalTime::new(local_time.mac_local_time),
        };
        let walker = ReceiveWalker::new(rx_dma.wifi_mac_rx_dma, Limits::round(dma));
        (access, walker)
    }
}

/// The Wi-Fi MAC in the state `S` that its block is in
/// ([`oer_ip_espressif_wifi_mac_block::AtReset`] and its neighbours; a run's is open), beside Wi-Fi's
/// words of the other blocks.
///
/// What the MAC does is written once, in its unit: it is reached by [`Self::mac`] and, of an open one,
/// `mac_mut`. The words of `MODEM_PWR` have their owner ([`WifiPowerWords`]). They and the baseband's receiver are
/// shut: the MAC, which only its clocks make reachable, opens them. Here stands what writes two of them
/// together.
///
/// ```compile_fail,E0382
/// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::registers::RadioAccess;
/// fn duplicate(owner: RadioAccess) -> (RadioAccess, RadioAccess) {
///     (owner, owner)
/// }
/// ```
///
/// ```compile_fail,E0499
/// use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::registers::RadioAccess;
/// fn overlap(owner: &mut RadioAccess) {
///     let first = owner.mac_mut();
///     let second = owner.mac_mut();
///     drop((first, second));
/// }
/// ```
#[must_use = "the MAC goes home to Wi-Fi's level"]
pub struct RadioAccess<
    M: MacPlaces = ChipPlaces,
    S = Open<<M as oer_soc_espressif_esp32s31_drivers_radio_clocks::places::ClockPlaces>::WifiMac>,
> {
    /// The MAC: every part of its block but the walker's and the interrupt
    /// banks'.
    pub(crate) mac: S,
    /// Wi-Fi's words of `MODEM_PWR`.
    pub(crate) power: WifiPowerWords<M::ModemPwr>,
    /// The baseband's noise floor.
    pub(crate) baseband: Shut<NoiseFloor<M::WifiBb>, Published>,
    /// The baseband's receiver of the low rates.
    pub(crate) baseband_rx: Shut<LowRateReceiver<M::WifiBb>, baseband::Bus>,
    /// The WDEVPWR interrupt bank: closed as Wi-Fi comes up.
    pub(crate) power_interrupts: ShutPowerInterrupts<M::ModemPwr>,
    pub(crate) local_time: MacLocalTime<M::ModemPwr>,
}

impl<M: MacPlaces, S> RadioAccess<M, S> {
    /// The same registers with the MAC in the state `into` brings it to.
    pub(crate) fn bring<T>(self, into: impl FnOnce(S) -> T) -> RadioAccess<M, T> {
        let (mac, beside) = self.part();
        beside.with(into(mac))
    }

    /// The MAC taken as in another state, for a run over a test's memories that begins in the middle: nothing is
    /// written for it. A product has the transitions alone, each with what it writes beside the MAC.
    #[cfg(any(test, feature = "test-support"))]
    pub fn modelled<T>(self, into: impl FnOnce(S) -> T) -> RadioAccess<M, T> {
        self.bring(into)
    }

    /// The MAC, and Wi-Fi's words of the other blocks beside it.
    pub(crate) fn part(self) -> (S, RadioAccess<M, ()>) {
        let Self {
            mac,
            power,
            baseband,
            baseband_rx,
            power_interrupts,
            local_time,
        } = self;
        let beside = RadioAccess {
            mac: (),
            power,
            baseband,
            baseband_rx,
            power_interrupts,
            local_time,
        };
        (mac, beside)
    }

    /// The MAC, to read.
    pub fn mac(&self) -> &Mac<M::WifiMac>
    where
        S: core::ops::Deref<Target = Mac<M::WifiMac>>,
    {
        &self.mac
    }
}

impl<M: MacPlaces> RadioAccess<M, ()> {
    /// The register set whole again, its MAC `mac`.
    pub(crate) fn with<S>(self, mac: S) -> RadioAccess<M, S> {
        let Self {
            mac: (),
            power,
            baseband,
            baseband_rx,
            power_interrupts,
            local_time,
        } = self;
        RadioAccess {
            mac,
            power,
            baseband,
            baseband_rx,
            power_interrupts,
            local_time,
        }
    }
}

impl<M: MacPlaces, Q> RadioAccess<M, Open<M::WifiMac, Q>> {
    /// The MAC's local time now, whose readings the receive headers carry.
    pub fn mac_local_time(&self) -> Reading<MacTime> {
        self.local_time.now(WithMac::of(&self.mac))
    }
}

impl<M: MacPlaces> RadioAccess<M, Off<M::WifiMac>> {
    /// Wi-Fi's registers with its clocks on, that of its power's block among them, as `powered` shows. The WDEVPWR
    /// bank is closed here, at each coming up: its enable lies outside the reset of the MAC's block,
    /// and that of Wi-Fi's power, so a cause that a run before left open would still stand.
    ///
    /// SOURCE: HW_S31_WDEVPWR_ENABLE_OUTLIVES_WIFI_POWER_20261227.
    pub(crate) fn clocked(self, powered: &WifiHeld) -> RadioAccess<M, Unreset<M::WifiMac>> {
        let mut access = self.bring(|mac| mac.clocked(powered));
        access
            .power_interrupts
            .opened(WithMac::of(&access.mac))
            .mask_all_power_interrupts();
        access
    }
}

/// The registers of the receive walker of this chip's MAC.
pub type WifiRxDmaRegisters<M = ChipPlaces> = ReceiveWalker<
    <M as oer_soc_espressif_esp32s31_drivers_radio_clocks::places::ClockPlaces>::WifiMac,
>;

/// The interrupt bank of Wi-Fi's words in `MODEM_PWR`, for as long as an open MAC lends it.
pub type MacPowerInterrupts<'m, M = ChipPlaces> =
    MacPowerInterruptRegisters<On<'m, <M as MacPlaces>::ModemPwr>>;

/// The words of the MAC's first interrupt bank that its handler has, of this chip.
pub type MacInterruptEventRegisters<M = ChipPlaces> =
    oer_ip_espressif_wifi_mac_block::events::MacInterruptEventRegisters<
        <M as oer_soc_espressif_esp32s31_drivers_radio_clocks::places::ClockPlaces>::WifiMac,
    >;

impl<M: MacPlaces, Q> RadioAccess<M, Open<M::WifiMac, Q>> {
    /// The baseband's measurement of the noise, lent to be read while the MAC is open.
    pub fn noise_floor(&self) -> &NoiseFloor<M::WifiBb> {
        self.baseband.read(WithMac::of(&self.mac))
    }
}
