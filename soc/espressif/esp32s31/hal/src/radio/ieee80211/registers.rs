//! The Wi-Fi MAC register owners and their operations.
//!
//! The owners hold the PAC's generated Wi-Fi MAC parts, taken from the
//! partitions of `oer_soc_espressif_esp32s31_pac::take`; every operation is a sequence of
//! the parts' field accessors, each vendor step with its `SOURCE:`. The
//! owners are generic over where the parts live ([`RadioPlaces`]): the chip
//! by default, or a journal's memories in a test, which runs the same operations.

use oer_ip_espressif_modem_pwr_block::{
    MacLocalTime, MacPowerInterruptRegisters, MacTime, ShutPowerInterrupts, WifiPowerWords,
};
use oer_ip_espressif_wifi_bb_block::registers::{LowRateReceiver, NoiseFloor, clocks as baseband};
use oer_ip_espressif_wifi_mac_block::{
    Mac, Off, Open, Unreset,
    receive::{Limits, ReceiveWalker},
};
use oer_portable_machine_mmio::{At, On, Placement, Shut};
use oer_portable_values_counter::Reading;
use oer_soc_espressif_esp32s31_pac::{
    instances,
    ownership::{
        MacLocalTimePeripherals, WifiInterruptPeripherals, WifiMacPeripherals, WifiRxDmaPeripherals,
    },
};

use crate::places::ChipPlaces;
use crate::radio::domain::WifiPowered;
use crate::radio::places::RadioPlaces;

#[cfg(any(test, feature = "test-support"))]
pub mod journal;

/// There is a MAC with its clocks on, and so the module of Wi-Fi's is held and its power gate is open: a MAC becomes
/// clocked by [`WifiPowered`] alone. It opens what stands beside the MAC: Wi-Fi's words of `MODEM_PWR`
/// (`CLK_WIFIPWR_EN`) and the baseband's receive block, which shares the clock of the MAC's register bus
/// (`CLK_WIFI_APB_EN`, HW_S31_WIFI_BB_BRX_NEEDS_WIFI_APB_20261226).
///
/// ```compile_fail,E0423
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::WithMac;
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

impl RadioAccess<ChipPlaces, Off<At<instances::WifiMac>>> {
    /// Assemble the Wi-Fi register set from the partitions of the PAC root. This performs no
    /// MMIO.
    pub(crate) fn new(
        WifiMacPeripherals {
            wifi_mac_words,
            wifi_mac_interrupt_events,
            wifi_mac_second_interrupt_events,
            wifi_power_words,
            wifi_phy_rate_oracle_wifi_bb,
            wifi_phy_rate_oracle_wifi_bb_brx,
        }: WifiMacPeripherals,
        interrupts: WifiInterruptPeripherals,
        local_time: MacLocalTimePeripherals,
    ) -> Self {
        Self {
            mac: Off::of(
                wifi_mac_words,
                wifi_mac_interrupt_events,
                wifi_mac_second_interrupt_events,
            ),
            power: WifiPowerWords::new(wifi_power_words),
            baseband: wifi_phy_rate_oracle_wifi_bb,
            baseband_rx: wifi_phy_rate_oracle_wifi_bb_brx,
            power_interrupts: power_interrupt_bank(interrupts),
            local_time: MacLocalTime::new(local_time.mac_local_time),
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<'a, A: oer_portable_machine_model::Answers, J: Copy>
    RadioAccess<crate::radio::places::journal::JournalPlaces<'a, A, J>>
{
    /// Every part over its instance's memory of `log`.
    fn hooked(log: &'a oer_portable_machine_model::JournalLog<A, J>) -> Self {
        use oer_ip_espressif_modem_pwr_block::registers::{
            InterruptEnable, InterruptEvents, LocalTime, WifiWords,
        };
        use oer_portable_machine_mmio::Block;
        Self {
            mac: Open::of_modelled(Mac::hooked(log)),
            power: WifiPowerWords::new(Shut::new(WifiWords::new(Block::hooked(log)))),
            baseband: NoiseFloor::new(Block::hooked(log)),
            baseband_rx: Shut::new(LowRateReceiver::new(Block::hooked(log))),
            power_interrupts: ShutPowerInterrupts::new(
                Shut::new(InterruptEnable::new(Block::hooked(log))),
                InterruptEvents::new(Block::hooked(log)),
            ),
            local_time: MacLocalTime::new(Shut::new(LocalTime::new(Block::hooked(log)))),
        }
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
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::RadioAccess;
/// fn duplicate(owner: RadioAccess) -> (RadioAccess, RadioAccess) {
///     (owner, owner)
/// }
/// ```
///
/// ```compile_fail,E0499
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::RadioAccess;
/// fn overlap(owner: &mut RadioAccess) {
///     let first = owner.mac_mut();
///     let second = owner.mac_mut();
///     drop((first, second));
/// }
/// ```
#[must_use = "the MAC goes home to Wi-Fi's level"]
pub struct RadioAccess<M: RadioPlaces = ChipPlaces, S = Open<<M as RadioPlaces>::WifiMac>> {
    /// The MAC: every part of its block but the walker's and the interrupt
    /// banks'.
    pub(crate) mac: S,
    /// Wi-Fi's words of `MODEM_PWR`.
    pub(crate) power: WifiPowerWords<M::ModemPwr>,
    /// The baseband's noise floor.
    pub(crate) baseband: NoiseFloor<M::WifiBb>,
    /// The baseband's receiver of the low rates.
    pub(crate) baseband_rx: Shut<LowRateReceiver<M::WifiBb>, baseband::Bus>,
    /// The WDEVPWR interrupt bank: closed as Wi-Fi comes up.
    pub(crate) power_interrupts: ShutPowerInterrupts<M::ModemPwr>,
    pub(crate) local_time: MacLocalTime<M::ModemPwr>,
}

impl<M: RadioPlaces, S> RadioAccess<M, S> {
    /// The same registers with the MAC in the state `into` brings it to.
    pub(crate) fn bring<T>(self, into: impl FnOnce(S) -> T) -> RadioAccess<M, T> {
        let (mac, beside) = self.part();
        beside.with(into(mac))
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

impl<M: RadioPlaces> RadioAccess<M, ()> {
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

impl<M: RadioPlaces, Q> RadioAccess<M, Open<M::WifiMac, Q>> {
    /// The MAC's local time now, whose readings the receive headers carry.
    pub fn mac_local_time(&self) -> Reading<MacTime> {
        self.local_time.now(WithMac::of(&self.mac))
    }
}

impl<M: RadioPlaces> RadioAccess<M, Off<M::WifiMac>> {
    /// Wi-Fi's registers with its clocks on and its power gate open, as `powered` shows. The WDEVPWR
    /// bank is closed here, at each coming up: its enable lies outside the reset of the MAC's block,
    /// and that of Wi-Fi's power, so a cause that a run before left open would still stand.
    ///
    /// SOURCE: HW_S31_WDEVPWR_ENABLE_OUTLIVES_WIFI_POWER_20261227.
    pub(crate) fn clocked(
        self,
        powered: &WifiPowered<'_, M>,
    ) -> RadioAccess<M, Unreset<M::WifiMac>> {
        let mut access = self.bring(|mac| mac.clocked(powered));
        access
            .power_interrupts
            .opened(WithMac::of(&access.mac))
            .mask_all_power_interrupts();
        access
    }
}

/// The registers of the receive walker of this chip's MAC.
pub type WifiRxDmaRegisters<M = ChipPlaces> = ReceiveWalker<<M as RadioPlaces>::WifiMac>;

/// Take the walker's registers, the MAC to be held to `limits`. This performs no MMIO.
pub(crate) const fn receive_walker(
    partition: WifiRxDmaPeripherals,
    limits: Limits,
) -> WifiRxDmaRegisters {
    let WifiRxDmaPeripherals { wifi_mac_rx_dma } = partition;
    ReceiveWalker::new(wifi_mac_rx_dma, limits)
}

/// The line that holds the MAC's block in its reset, as the owner of its word lends it.
pub(crate) type MacResetLine<'l, P> =
    oer_soc_espressif_esp32s31_pac::modem_syscon::ModemSysconResetsWifiMac<'l, P>;

/// The Wi-Fi power interrupt's bank, as the root hands it out.
const fn power_interrupt_bank(
    partition: WifiInterruptPeripherals,
) -> ShutPowerInterrupts<At<instances::ModemPwr>> {
    let WifiInterruptPeripherals {
        wifi_power_interrupt_enable,
        wifi_power_interrupt_events,
    } = partition;
    ShutPowerInterrupts::new(wifi_power_interrupt_enable, wifi_power_interrupt_events)
}

/// The interrupt bank of Wi-Fi's words in `MODEM_PWR`, for as long as an open MAC lends it.
pub type MacPowerInterrupts<'m, M = ChipPlaces> =
    MacPowerInterruptRegisters<On<'m, <M as RadioPlaces>::ModemPwr>>;

/// The words of the MAC's first interrupt bank that its handler has, of this chip.
pub type MacInterruptEventRegisters<M = ChipPlaces> =
    oer_ip_espressif_wifi_mac_block::events::MacInterruptEventRegisters<
        <M as RadioPlaces>::WifiMac,
    >;

impl<M: RadioPlaces, S> RadioAccess<M, S> {
    /// The baseband's measurement of the noise, lent to be read.
    pub const fn noise_floor(&self) -> &NoiseFloor<M::WifiBb> {
        &self.baseband
    }
}
